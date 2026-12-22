//! Single-surface `wlr-layer-shell` host for GlassKey built on `layershellev`
//! and `iced_renderer::fallback` (`wgpu` first, automatic `tiny-skia` CPU fallback).
//!
//! Critical properties for an on-screen keyboard:
//! - `Layer::Overlay` so it floats above applications and fullscreen windows.
//! - `KeyboardInteractivity::None` so it NEVER steals keyboard focus.
//! - `ExclusiveZone(0)` so it never reflows tiled/maximized windows.
//! - `ext_background_effect_v1` rounded-rect blur + matching rounded-rect input
//!   region so clicks outside the floating glass dock pass straight through.

use std::{
    collections::HashSet,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context as TaskContext, Poll},
    time::Instant,
};

use iced_core::{
    Color, Event as IcedEvent, Point, Size, clipboard as core_clipboard, mouse, touch,
    widget::operation,
    window::{Event as IcedWindowEvent, Id as IcedId, RedrawRequest},
};
use iced_futures::Runtime;
use iced_graphics::{Compositor as _, Shell, Viewport};
use iced_program::{Instance, Program as IcedProgram};
use iced_runtime::{Action, user_interface};
use layershellev::{
    LayerShellEvent, RefreshRequest, ReturnData, StartMode, WindowState, WindowWrapper,
    calloop::channel::{Sender, channel},
    id::Id as LayerShellId,
    reexport::{
        Anchor, KeyboardInteractivity, Layer,
        wp_cursor_shape_device_v1::{Shape, ShapeName},
        wp_viewport::WpViewport,
    },
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::{
        Backend, ObjectData, ObjectId,
        protocol::{Argument, Message as WlMessage},
    },
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor,
        wl_output::{self, WlOutput},
        wl_pointer::ButtonState,
        wl_region::WlRegion,
        wl_registry,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::{self, Capability, ExtBackgroundEffectManagerV1},
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
};

use crate::{
    cli::OutputTarget,
    message::{Message, RenderCaps},
    theme,
};

/// Padding geometry describing where the floating glass dock sits inside the layer surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockRegions {
    pub pad_top: i32,
    pub pad_right: i32,
    pub pad_bottom: i32,
    pub pad_left: i32,
    pub is_gpu: bool,
    /// How far the dock is shifted down while it slides in or out.
    pub offset_y: i32,
    /// Ask the compositor to blur behind the dock.
    pub blur: bool,
}

/// What the UI tells the host about the frame it is about to draw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameHints {
    /// Something moves: send `AnimTick` before every frame and keep drawing.
    pub animating: bool,
    pub offset_y: i32,
    pub blur: bool,
}

impl DockRegions {
    pub fn for_backend(is_gpu: bool) -> Self {
        let still = Self {
            pad_top: 0,
            pad_right: 0,
            pad_bottom: 0,
            pad_left: 0,
            is_gpu: false,
            offset_y: 0,
            blur: false,
        };
        if is_gpu {
            Self {
                pad_top: theme::SHADOW_PAD_TOP as i32,
                pad_right: theme::SHADOW_PAD_RIGHT as i32,
                pad_bottom: theme::SHADOW_PAD_BOTTOM as i32,
                pad_left: theme::SHADOW_PAD_LEFT as i32,
                is_gpu: true,
                ..still
            }
        } else {
            still
        }
    }

    pub fn dock_rect(self, surface_w: u32, surface_h: u32) -> RoundedRect {
        RoundedRect {
            x: self.pad_left,
            y: self.pad_top + self.offset_y,
            w: (surface_w as i32 - self.pad_left - self.pad_right).max(0),
            h: (surface_h as i32 - self.pad_top - self.pad_bottom).max(0),
            r: theme::RADIUS_DOCK as i32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundedRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strip {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Decomposes a rounded rectangle into horizontal 1px corner strips plus one solid
/// central band, clipped to `[0, clip_w) x [0, clip_h)`.
pub fn rounded_rect_strips(rect: RoundedRect, clip_w: i32, clip_h: i32) -> Vec<Strip> {
    if rect.w <= 0 || rect.h <= 0 || clip_w <= 0 || clip_h <= 0 {
        return Vec::new();
    }
    let r = rect.r.max(0).min(rect.w / 2).min(rect.h / 2);
    let mut strips = Vec::with_capacity((r as usize) * 2 + 1);

    let push_clipped = |out: &mut Vec<Strip>, x: i32, y: i32, w: i32, h: i32| {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(clip_w);
        let y1 = (y + h).min(clip_h);
        if x1 > x0 && y1 > y0 {
            out.push(Strip {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            });
        }
    };

    if r == 0 {
        push_clipped(&mut strips, rect.x, rect.y, rect.w, rect.h);
        return strips;
    }

    // Center body spanning full width.
    let mid_h = rect.h - r * 2;
    if mid_h > 0 {
        push_clipped(&mut strips, rect.x, rect.y + r, rect.w, mid_h);
    }

    // Top and bottom mirror-symmetric rounded caps.
    let rf = r as f32;
    let r2 = rf * rf;
    for dy in 0..r {
        let dist_y = rf - (dy as f32 + 0.5);
        let chord = (r2 - dist_y * dist_y).max(0.0).sqrt();
        let inset = (rf - chord).ceil() as i32;
        let sw = rect.w - inset * 2;
        if sw > 0 {
            push_clipped(&mut strips, rect.x + inset, rect.y + dy, sw, 1);
            push_clipped(
                &mut strips,
                rect.x + inset,
                rect.y + rect.h - 1 - dy,
                sw,
                1,
            );
        }
    }

    strips
}

/// Computes `(surface_height, (margin_top, margin_right, margin_bottom, margin_left))`.
pub fn initial_surface_layout(prefers_gpu: bool) -> (u32, (i32, i32, i32, i32)) {
    if prefers_gpu {
        // Shadow apron already occupies the 14 px left/right/bottom screen margins.
        (theme::LAYER_SURFACE_HEIGHT_GPU, (0, 0, 0, 0))
    } else {
        (
            theme::DOCK_HEIGHT as u32,
            (
                0,
                theme::LAYER_MARGIN,
                theme::LAYER_MARGIN,
                theme::LAYER_MARGIN,
            ),
        )
    }
}

fn compute_viewport_metrics(
    width: u32,
    height: u32,
    scale: f64,
    has_viewport: bool,
) -> (Size<u32>, f64) {
    if has_viewport {
        let physical = Size::new(
            (width as f64 * scale).round().max(1.0) as u32,
            (height as f64 * scale).round().max(1.0) as u32,
        );
        (physical, scale)
    } else {
        let int_scale = scale.round().max(1.0) as u32;
        let physical = Size::new(
            width.saturating_mul(int_scale).max(1),
            height.saturating_mul(int_scale).max(1),
        );
        (physical, int_scale as f64)
    }
}

pub fn prefers_gpu_backend() -> bool {
    match std::env::var("ICED_BACKEND") {
        Ok(val) => {
            let trimmed = val.trim();
            !(trimmed.eq_ignore_ascii_case("tiny-skia")
                || trimmed.eq_ignore_ascii_case("tiny_skia"))
        }
        Err(_) => true,
    }
}

// ---------------------------------------------------------------------------
// Wayland blur helper (ext_background_effect_manager_v1)
// ---------------------------------------------------------------------------

struct BlurManagerData {
    capability_blur: Arc<AtomicBool>,
}

impl ObjectData for BlurManagerData {
    fn event(
        self: Arc<Self>,
        _backend: &Backend,
        msg: WlMessage<ObjectId, std::os::unix::io::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        if msg.opcode == 0
            && let Some(Argument::Uint(flags)) = msg.args.first()
        {
            let supported = Capability::from_bits_truncate(*flags).contains(Capability::Blur);
            self.capability_blur.store(supported, Ordering::Relaxed);
        }
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

struct NoopObjectData;

impl ObjectData for NoopObjectData {
    fn event(
        self: Arc<Self>,
        _backend: &Backend,
        _msg: WlMessage<ObjectId, std::os::unix::io::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

struct OutputProbe;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for OutputProbe {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

struct OutputNameData {
    name: Arc<std::sync::Mutex<Option<String>>>,
}

impl ObjectData for OutputNameData {
    fn event(
        self: Arc<Self>,
        backend: &Backend,
        msg: WlMessage<ObjectId, std::os::unix::io::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        let conn = Connection::from_backend(backend.clone());
        if let Ok((_proxy, wl_output::Event::Name { name })) = WlOutput::parse_event(&conn, msg)
            && let Ok(mut slot) = self.name.lock()
        {
            *slot = Some(name);
        }
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

fn is_builtin_panel_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"edp-") || p.eq_ignore_ascii_case(b"dsi-"))
        || bytes
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"lvds-"))
}

fn select_target_output<T>(
    candidates: Vec<(T, Option<String>)>,
    target: &OutputTarget,
) -> (Option<T>, Vec<T>) {
    let mut matched = None;
    let mut unused = Vec::new();
    for (output, name) in candidates {
        let is_match = match (&name, target) {
            (Some(n), OutputTarget::Handheld) => is_builtin_panel_name(n),
            (Some(n), OutputTarget::Connector(wanted)) => n == wanted,
            _ => false,
        };
        if matched.is_none() && is_match {
            matched = Some(output);
        } else {
            unused.push(output);
        }
    }
    (matched, unused)
}

/// Resolves `--output <handheld|active|connector>` to a `layershellev::StartMode`
/// by matching `wl_output::Event::Name` on the shared Wayland connection.
///
/// For `OutputTarget::Handheld`, prefers the first built-in panel (`eDP-`,
/// `DSI-`, or `LVDS-`, case-insensitive) and falls back silently to
/// `StartMode::Active` when none is present.
fn resolve_start_mode(connection: &Connection, target: &OutputTarget) -> StartMode {
    if matches!(target, OutputTarget::Active) {
        return StartMode::Active;
    }

    let warn_target = match target {
        OutputTarget::Connector(wanted) => Some(wanted.as_str()),
        OutputTarget::Handheld | OutputTarget::Active => None,
    };

    let Ok((globals, mut queue)) = registry_queue_init::<OutputProbe>(connection) else {
        if let Some(wanted) = warn_target {
            eprintln!(
                "glasskey-ui: failed to query Wayland outputs for '{wanted}', falling back to active"
            );
        }
        return StartMode::Active;
    };

    let output_globals: Vec<(u32, u32)> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == "wl_output" && g.version >= 4)
            .map(|g| (g.name, g.version.min(4)))
            .collect()
    });

    if output_globals.is_empty() {
        if let Some(wanted) = warn_target {
            eprintln!(
                "glasskey-ui: no wl_output v4+ globals available for '{wanted}', falling back to active"
            );
        }
        return StartMode::Active;
    }

    let registry = globals.registry();
    let mut bound: Vec<(WlOutput, Arc<std::sync::Mutex<Option<String>>>)> =
        Vec::with_capacity(output_globals.len());

    for (global_name, version) in output_globals {
        let slot = Arc::new(std::sync::Mutex::new(None));
        let req = wl_registry::Request::Bind {
            name: global_name,
            id: (WlOutput::interface(), version),
        };
        let data = Arc::new(OutputNameData { name: slot.clone() });
        match registry.send_constructor::<WlOutput>(req, data) {
            Ok(output) => bound.push((output, slot)),
            Err(err) => {
                if warn_target.is_some() {
                    eprintln!("glasskey-ui: failed to bind wl_output {global_name}: {err}");
                }
            }
        }
    }

    if let Err(err) = queue.roundtrip(&mut OutputProbe) {
        if let Some(wanted) = warn_target {
            eprintln!(
                "glasskey-ui: wl_output roundtrip failed while locating '{wanted}': {err}; falling back to active"
            );
        }
        for (output, _) in bound {
            output.release();
        }
        return StartMode::Active;
    }

    let candidates: Vec<(WlOutput, Option<String>)> = bound
        .into_iter()
        .map(|(output, slot)| {
            let name = slot.lock().ok().and_then(|s| s.clone());
            (output, name)
        })
        .collect();
    let names: Vec<Option<String>> = candidates.iter().map(|c| c.1.clone()).collect();
    if let Some(name) = names.into_iter().flatten().find(|name| match target {
        OutputTarget::Handheld => is_builtin_panel_name(name),
        OutputTarget::Connector(wanted) => name == wanted,
        OutputTarget::Active => false,
    }) {
        // The backdrop must be captured from the same screen.
        crate::backdrop::set_output_name(&name);
    }
    let (matched, unused) = select_target_output(candidates, target);

    for output in unused {
        output.release();
    }

    if let Some(output) = matched {
        StartMode::TargetOutput(output)
    } else {
        if let Some(wanted) = warn_target {
            eprintln!("glasskey-ui: output '{wanted}' not found, falling back to active");
        }
        StartMode::Active
    }
}

struct WaylandEffects {
    compositor: WlCompositor,
    qh: QueueHandle<WindowState<IcedId>>,
    blur_manager: Option<ExtBackgroundEffectManagerV1>,
    blur_capability: Arc<AtomicBool>,
    blur_surface: Option<ExtBackgroundEffectSurfaceV1>,
    last_region_key: Option<(u32, u32, DockRegions, bool)>,
    last_reported_blur: Option<bool>,
}

impl WaylandEffects {
    fn bind(
        globals: &GlobalList,
        qh: &QueueHandle<WindowState<IcedId>>,
        compositor: WlCompositor,
    ) -> Self {
        let blur_capability = Arc::new(AtomicBool::new(false));
        let mut manager: Option<ExtBackgroundEffectManagerV1> = None;

        let found = globals.contents().with_list(|list| {
            list.iter()
                .find(|g| g.interface == "ext_background_effect_manager_v1" && g.version >= 1)
                .map(|g| (g.name, g.version.min(1)))
        });

        if let Some((name, version)) = found {
            let registry = globals.registry();
            let req = wl_registry::Request::Bind {
                name,
                id: (ExtBackgroundEffectManagerV1::interface(), version),
            };
            let data = Arc::new(BlurManagerData {
                capability_blur: blur_capability.clone(),
            });
            match registry.send_constructor::<ExtBackgroundEffectManagerV1>(req, data) {
                Ok(m) => manager = Some(m),
                Err(err) => {
                    eprintln!(
                        "glasskey-ui: failed to bind ext_background_effect_manager_v1: {err}"
                    );
                }
            }
        }

        Self {
            compositor,
            qh: qh.clone(),
            blur_manager: manager,
            blur_capability,
            blur_surface: None,
            last_region_key: None,
            last_reported_blur: None,
        }
    }

    fn blur_available(&self) -> bool {
        self.blur_manager.is_some() && self.blur_capability.load(Ordering::Relaxed)
    }

    fn ensure_blur_surface(&mut self, wl_surface: &WlSurface) {
        if self.blur_surface.is_some() {
            return;
        }
        let Some(manager) = &self.blur_manager else {
            return;
        };
        let req = ext_background_effect_manager_v1::Request::GetBackgroundEffect {
            surface: wl_surface.clone(),
        };
        match manager.send_constructor::<ExtBackgroundEffectSurfaceV1>(req, Arc::new(NoopObjectData))
        {
            Ok(effect) => self.blur_surface = Some(effect),
            Err(err) => {
                eprintln!("glasskey-ui: failed to create background effect surface: {err}");
            }
        }
    }

    fn apply_regions(
        &mut self,
        wl_surface: &WlSurface,
        surface_w: u32,
        surface_h: u32,
        regions: DockRegions,
    ) {
        let blur_on = self.blur_available() && regions.is_gpu && regions.blur;
        let key = (surface_w, surface_h, regions, blur_on);
        if self.last_region_key == Some(key) {
            return;
        }
        self.last_region_key = Some(key);

        let dock = regions.dock_rect(surface_w, surface_h);
        let cw = surface_w as i32;
        let ch = surface_h as i32;
        let strips = rounded_rect_strips(dock, cw, ch);

        // Input region matches the rounded dock so clicks on shadow aprons and
        // outside corner arcs pass right through to underlying applications.
        let input_region: WlRegion = self.compositor.create_region(&self.qh, ());
        for strip in &strips {
            input_region.add(strip.x, strip.y, strip.w, strip.h);
        }
        wl_surface.set_input_region(Some(&input_region));
        input_region.destroy();

        // Blur region uses the exact same rounded-rect strips behind the dock.
        if self.blur_manager.is_some() {
            self.ensure_blur_surface(wl_surface);
            if let Some(effect) = &self.blur_surface {
                if blur_on {
                    let blur_region: WlRegion = self.compositor.create_region(&self.qh, ());
                    for strip in &strips {
                        blur_region.add(strip.x, strip.y, strip.w, strip.h);
                    }
                    effect.set_blur_region(Some(&blur_region));
                    blur_region.destroy();
                } else {
                    effect.set_blur_region(None);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Iced runtime plumbing (no clipboard thread)
// ---------------------------------------------------------------------------

struct NoopClipboard;

impl core_clipboard::Clipboard for NoopClipboard {
    fn read(&self, _kind: core_clipboard::Kind) -> Option<String> {
        None
    }

    fn write(&mut self, _kind: core_clipboard::Kind, _contents: String) {}
}

struct LayerProxy<T: Send + 'static> {
    sender: Sender<T>,
}

impl<T: Send + 'static> Clone for LayerProxy<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
        }
    }
}

impl iced_graphics::shell::Notifier for LayerProxy<Action<Message>> {
    fn request_redraw(&self) {
        let _ = self.sender.send(Action::Reload);
    }

    fn invalidate_layout(&self) {
        let _ = self.sender.send(Action::Reload);
    }
}

impl<T: Send + 'static> iced_futures::futures::Sink<T> for LayerProxy<T> {
    type Error = iced_futures::futures::channel::mpsc::SendError;

    fn poll_ready(
        self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn start_send(self: Pin<&mut Self>, item: T) -> Result<(), Self::Error> {
        let _ = self.sender.send(item);
        Ok(())
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(
        self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}

type LayerRenderer = iced_renderer::Renderer;
type LayerCompositor = <LayerRenderer as iced_graphics::compositor::Default>::Compositor;

pub struct HostConfig<S, U, V, Sub, Style> {
    pub hints: fn(&S) -> FrameHints,
    pub namespace: &'static str,
    pub output: OutputTarget,
    pub boot: fn() -> S,
    pub update: U,
    pub view: V,
    pub subscription: Sub,
    pub style: Style,
}

struct BridgeProgram<S, U, V, Sub, Style> {
    hints: fn(&S) -> FrameHints,
    last_hints: Arc<Mutex<FrameHints>>,
    boot: fn() -> S,
    update: U,
    view: V,
    subscription: Sub,
    style: Style,
}

impl<S, U, V, Sub, Style> IcedProgram for BridgeProgram<S, U, V, Sub, Style>
where
    S: 'static,
    U: Fn(&mut S, Message) -> iced::Task<Message> + 'static,
    V: for<'a> Fn(&'a S) -> iced::Element<'a, Message> + 'static,
    Sub: Fn(&S) -> iced::Subscription<Message> + 'static,
    Style: Fn(&S, &iced::Theme) -> iced::theme::Style + 'static,
{
    type State = S;
    type Message = Message;
    type Theme = iced::Theme;
    type Renderer = LayerRenderer;
    type Executor = iced_futures::backend::default::Executor;

    fn name() -> &'static str {
        "glasskey-ui"
    }

    fn boot(&self) -> (Self::State, iced::Task<Self::Message>) {
        let state = (self.boot)();
        if let Ok(mut slot) = self.last_hints.lock() {
            *slot = (self.hints)(&state);
        }
        (state, iced::Task::none())
    }

    fn settings(&self) -> iced_core::Settings {
        iced_core::Settings::default()
    }

    fn window(&self) -> Option<iced::window::Settings> {
        None
    }

    fn update(
        &self,
        state: &mut Self::State,
        message: Self::Message,
    ) -> iced::Task<Self::Message> {
        let task = (self.update)(state, message);
        if let Ok(mut slot) = self.last_hints.lock() {
            *slot = (self.hints)(state);
        }
        task
    }

    fn view<'a>(
        &self,
        state: &'a Self::State,
        _window: IcedId,
    ) -> iced::Element<'a, Self::Message, Self::Theme, Self::Renderer> {
        (self.view)(state)
    }

    fn theme(&self, _state: &Self::State, _window: IcedId) -> Option<Self::Theme> {
        Some(iced::Theme::Dark)
    }

    fn style(&self, state: &Self::State, theme: &Self::Theme) -> iced_core::theme::Style {
        (self.style)(state, theme)
    }

    fn subscription(&self, state: &Self::State) -> iced::Subscription<Self::Message> {
        (self.subscription)(state)
    }
}

type HostAction = Action<Message>;
type HostRuntime<E> = Runtime<E, LayerProxy<HostAction>, HostAction>;

struct HostContext<P>
where
    P: IcedProgram<Message = Message, Renderer = LayerRenderer, Theme = iced::Theme> + 'static,
{
    application: Instance<P>,
    runtime: HostRuntime<P::Executor>,
    proxy: LayerProxy<HostAction>,
    compositor_settings: iced_graphics::Settings,
    compositor: Option<LayerCompositor>,
    renderer: Option<LayerRenderer>,
    surface: Option<<LayerCompositor as iced_graphics::Compositor>::Surface>,
    wpviewport: Option<WpViewport>,
    last_buffer_scale: Option<i32>,
    iced_id: IcedId,
    layer_id: Option<LayerShellId>,
    window_size: Size<u32>,
    scale_factor: f64,
    cached_surface_dims: Option<(Size<u32>, f32)>,
    viewport: Viewport,
    ui_cache: Option<user_interface::Cache>,
    cursor_pos: Option<Point>,
    mouse_on_surface: bool,
    active_touches: HashSet<u64>,
    mouse_interaction: mouse::Interaction,
    effects: Option<WaylandEffects>,
    iced_events: Vec<IcedEvent>,
    messages: Vec<Message>,
    is_gpu: bool,
    configured_layout_for_gpu: bool,
    last_reported_size: Option<(u32, u32)>,
    init_failed: bool,
    last_hints: Arc<Mutex<FrameHints>>,
}

impl<P> HostContext<P>
where
    P: IcedProgram<Message = Message, Renderer = LayerRenderer, Theme = iced::Theme> + 'static,
{
    fn hints(&self) -> FrameHints {
        self.last_hints.lock().map(|slot| *slot).unwrap_or_default()
    }

    fn sync_viewport(&mut self, width: u32, height: u32, scale: f64, wl_surface: &WlSurface) {
        self.window_size = Size::new(width, height);
        let has_viewport = self.wpviewport.is_some();
        let (physical, eff_scale) = compute_viewport_metrics(width, height, scale, has_viewport);
        self.scale_factor = eff_scale;
        self.viewport = Viewport::with_physical_size(physical, eff_scale as f32);
        if let Some(vp) = &self.wpviewport {
            vp.set_destination(width as i32, height as i32);
        } else {
            let int_scale = eff_scale as i32;
            if self.last_buffer_scale != Some(int_scale) && wl_surface.version() >= 3 {
                self.last_buffer_scale = Some(int_scale);
                wl_surface.set_buffer_scale(int_scale);
            }
        }
    }

    fn report_render_caps(&mut self, force: bool) {
        let blur = self.is_gpu
            && self
                .effects
                .as_ref()
                .is_some_and(WaylandEffects::blur_available);
        let logical = self.viewport.logical_size();
        let size_key = (logical.width.round() as u32, logical.height.round() as u32);
        let blur_changed = self
            .effects
            .as_ref()
            .is_some_and(|e| e.last_reported_blur != Some(blur));
        let size_changed = self.last_reported_size != Some(size_key);
        if force || blur_changed || size_changed {
            if let Some(effects) = &mut self.effects {
                effects.last_reported_blur = Some(blur);
            }
            self.last_reported_size = Some(size_key);
            self.messages.push(Message::RenderCaps(RenderCaps {
                is_gpu: self.is_gpu,
                blur_available: blur,
                surface_w: logical.width.max(1.0),
                surface_h: logical.height.max(1.0),
            }));
        }
    }

    fn build_ui<'a>(
        renderer: &mut LayerRenderer,
        application: &'a Instance<P>,
        cache: user_interface::Cache,
        logical_size: Size<f32>,
        iced_id: IcedId,
    ) -> user_interface::UserInterface<'a, Message, iced::Theme, LayerRenderer> {
        user_interface::UserInterface::build(
            application.view(iced_id),
            logical_size,
            cache,
            renderer,
        )
    }

    fn run_update(&mut self, ev: &mut WindowState<IcedId>) -> bool {
        if self.messages.is_empty() {
            return false;
        }
        let mut changed = false;
        for msg in self.messages.drain(..) {
            changed = true;
            let task = self.runtime.enter(|| self.application.update(msg));
            if let Some(stream) = iced_runtime::task::into_stream(task) {
                self.runtime.run(stream);
            }
        }
        if changed {
            let sub = self.runtime.enter(|| self.application.subscription());
            let recipes = iced_futures::subscription::into_recipes(sub.map(Action::Output));
            self.runtime.track(recipes);
            ev.request_refresh_all(RefreshRequest::NextFrame);
        }
        changed
    }

    fn handle_action(
        &mut self,
        ev: &mut WindowState<IcedId>,
        action: HostAction,
        should_exit: &mut bool,
    ) {
        match action {
            Action::Output(msg) => {
                self.messages.push(msg);
            }
            Action::Widget(op) => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let cache = self.ui_cache.take().unwrap_or_default();
                let mut ui = Self::build_ui(
                    renderer,
                    &self.application,
                    cache,
                    self.viewport.logical_size(),
                    self.iced_id,
                );
                let mut current = Some(op);
                while let Some(mut next_op) = current.take() {
                    ui.operate(renderer, next_op.as_mut());
                    match next_op.finish() {
                        operation::Outcome::None | operation::Outcome::Some(()) => {}
                        operation::Outcome::Chain(chained) => current = Some(chained),
                    }
                }
                self.ui_cache = Some(ui.into_cache());
                ev.request_refresh_all(RefreshRequest::NextFrame);
            }
            Action::Window(win_action) => {
                if matches!(win_action, iced_runtime::window::Action::Close(_)) {
                    *should_exit = true;
                }
            }
            Action::LoadFont { bytes, channel } => {
                if let Some(comp) = &mut self.compositor {
                    comp.load_font(bytes);
                    let _ = channel.send(Ok(()));
                }
            }
            Action::Exit => {
                *should_exit = true;
            }
            Action::Reload => {
                ev.request_refresh_all(RefreshRequest::NextFrame);
            }
            Action::System(_) | Action::Clipboard(_) | Action::Image(_) => {}
        }
    }

    fn handle_refresh(&mut self, ev: &mut WindowState<IcedId>, lid: LayerShellId) {
        // Advance animations right before drawing, in step with the display.
        if self.hints().animating {
            self.messages.push(Message::AnimTick(Instant::now()));
        }
        self.run_update(ev);

        let Some(ls_win) = ev.get_unit_with_id(lid) else {
            return;
        };
        let (width, height) = ls_win.get_size();
        let scale = ls_win.scale_float();
        if width == 0 || height == 0 || scale <= 0.0 || !scale.is_finite() {
            return;
        }
        let wl_surface = ls_win.get_wlsurface().clone();
        let ls_wrapper = ls_win.gen_wrapper();

        if self.layer_id.is_none() {
            self.layer_id = Some(lid);
            self.wpviewport = ls_win.gen_wrapper().viewport.clone();
            // If we tried wgpu apron layout but fell back to CPU tiny-skia, shrink the
            // surface apron and restore the 14px compositor margin before presenting.
            if self.configured_layout_for_gpu && !self.is_gpu {
                self.configured_layout_for_gpu = false;
                let (h, margin) = initial_surface_layout(false);
                ls_win.set_margin(margin);
                ls_win.set_size((0, h));
                wl_surface.commit();
                return;
            }
        }

        self.sync_viewport(width, height, scale, &wl_surface);
        self.report_render_caps(false);
        self.run_update(ev);
        let hints = self.hints();

        let Some(comp) = self.compositor.as_mut() else {
            return;
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if self.surface.is_none() {
            let physical = self.viewport.physical_size();
            self.surface =
                Some(comp.create_surface(Arc::new(ls_wrapper), physical.width, physical.height));
            self.cached_surface_dims = Some((physical, self.viewport.scale_factor()));
        }
        let Some(surface) = self.surface.as_mut() else {
            return;
        };

        let physical = self.viewport.physical_size();
        if self.cached_surface_dims != Some((physical, self.viewport.scale_factor())) {
            self.cached_surface_dims = Some((physical, self.viewport.scale_factor()));
            comp.configure_surface(surface, physical.width, physical.height);
        }

        let cursor = if ev.is_mouse_surface(lid) || !self.active_touches.is_empty() {
            self.cursor_pos
                .map(mouse::Cursor::Available)
                .unwrap_or(mouse::Cursor::Unavailable)
        } else {
            mouse::Cursor::Unavailable
        };

        let theme = self
            .application
            .theme(self.iced_id)
            .unwrap_or(iced::Theme::Dark);
        let style = self.application.style(&theme);

        // Apply rounded Wayland input + blur regions before committing.
        let regions = DockRegions {
            offset_y: hints.offset_y,
            blur: hints.blur,
            ..DockRegions::for_backend(self.is_gpu)
        };
        if let Some(effects) = &mut self.effects {
            effects.apply_regions(&wl_surface, width, height, regions);
        }

        let cache = self.ui_cache.take().unwrap_or_default();
        let mut ui = Self::build_ui(
            renderer,
            &self.application,
            cache,
            self.viewport.logical_size(),
            self.iced_id,
        );

        let events = [IcedEvent::Window(IcedWindowEvent::RedrawRequested(
            Instant::now(),
        ))];
        let (ui_state, statuses) =
            ui.update(&events, cursor, renderer, &mut NoopClipboard, &mut self.messages);
        for (idx, event) in events.into_iter().enumerate() {
            let status = statuses
                .get(idx)
                .copied()
                .unwrap_or(iced_core::event::Status::Ignored);
            self.runtime
                .broadcast(iced_futures::subscription::Event::Interaction {
                    window: self.iced_id,
                    event,
                    status,
                });
        }
        ui.draw(
            renderer,
            &theme,
            &iced_core::renderer::Style {
                text_color: style.text_color,
            },
            cursor,
        );
        self.ui_cache = Some(ui.into_cache());

        let (redraw_req, mouse_interaction) = match ui_state {
            user_interface::State::Updated {
                redraw_request,
                mouse_interaction,
                ..
            } => (redraw_request, mouse_interaction),
            user_interface::State::Outdated => (RedrawRequest::NextFrame, self.mouse_interaction),
        };
        match redraw_req {
            RedrawRequest::NextFrame => ev.request_refresh(lid, RefreshRequest::NextFrame),
            RedrawRequest::At(at) => ev.request_refresh(lid, RefreshRequest::At(at)),
            RedrawRequest::Wait => {}
        }

        if mouse_interaction != self.mouse_interaction {
            self.mouse_interaction = mouse_interaction;
            let shape = cursor_shape_name(mouse_interaction).to_owned();
            for pointer in ev.get_pointers() {
                ev.append_return_data(ReturnData::RequestSetCursorShape((shape.clone(), pointer)));
            }
        }

        let present_result = comp.present(
            renderer,
            surface,
            &self.viewport,
            Color::TRANSPARENT,
            || ev.request_next_present(lid),
        );
        if let Err(err) = present_result {
            match err {
                iced_graphics::compositor::SurfaceError::Outdated
                | iced_graphics::compositor::SurfaceError::Lost => {
                    self.cached_surface_dims = None;
                    ev.request_refresh(lid, RefreshRequest::NextFrame);
                }
                other => eprintln!("glasskey-ui: present error: {other:?}"),
            }
        }

        if !self.messages.is_empty() {
            self.run_update(ev);
        }
        // Nothing is redrawn once everything rests.
        if self.hints().animating {
            ev.request_refresh(lid, RefreshRequest::NextFrame);
        }
    }

    fn handle_normal_dispatch(&mut self, ev: &mut WindowState<IcedId>) {
        self.report_render_caps(false);

        if !self.iced_events.is_empty() {
            let events = std::mem::take(&mut self.iced_events);
            if let Some(renderer) = self.renderer.as_mut() {
                let cursor = self
                    .cursor_pos
                    .map(mouse::Cursor::Available)
                    .unwrap_or(mouse::Cursor::Unavailable);
                let cache = self.ui_cache.take().unwrap_or_default();
                let mut ui = Self::build_ui(
                    renderer,
                    &self.application,
                    cache,
                    self.viewport.logical_size(),
                    self.iced_id,
                );

                let mut need_next_frame = false;
                let mut earliest_at: Option<Instant> = None;
                let mut latest_interaction = self.mouse_interaction;

                for event in events {
                    let (ev_cursor, touch_release_id) = match &event {
                        IcedEvent::Touch(touch::Event::FingerPressed { position, .. })
                        | IcedEvent::Touch(touch::Event::FingerMoved { position, .. }) => {
                            (mouse::Cursor::Available(*position), None)
                        }
                        IcedEvent::Touch(touch::Event::FingerLifted { id, position })
                        | IcedEvent::Touch(touch::Event::FingerLost { id, position }) => {
                            (mouse::Cursor::Available(*position), Some(id.0))
                        }
                        _ => (cursor, None),
                    };

                    let (ui_state, statuses) = ui.update(
                        std::slice::from_ref(&event),
                        ev_cursor,
                        renderer,
                        &mut NoopClipboard,
                        &mut self.messages,
                    );
                    match ui_state {
                        user_interface::State::Outdated => need_next_frame = true,
                        user_interface::State::Updated {
                            redraw_request,
                            mouse_interaction,
                            ..
                        } => {
                            latest_interaction = mouse_interaction;
                            match redraw_request {
                                RedrawRequest::NextFrame => need_next_frame = true,
                                RedrawRequest::At(at) => {
                                    earliest_at = Some(match earliest_at {
                                        Some(prev) => prev.min(at),
                                        None => at,
                                    });
                                }
                                RedrawRequest::Wait => {}
                            }
                        }
                    }

                    let status = statuses
                        .first()
                        .copied()
                        .unwrap_or(iced_core::event::Status::Ignored);
                    self.runtime
                        .broadcast(iced_futures::subscription::Event::Interaction {
                            window: self.iced_id,
                            event,
                            status,
                        });

                    if let Some(id) = touch_release_id {
                        self.active_touches.remove(&id);
                        let has_mouse = self.mouse_on_surface
                            || self.layer_id.is_some_and(|lid| ev.is_mouse_surface(lid));
                        if self.active_touches.is_empty() && !has_mouse {
                            self.cursor_pos = None;
                        }
                    }
                }

                self.ui_cache = Some(ui.into_cache());

                if let Some(lid) = self.layer_id {
                    if need_next_frame {
                        ev.request_refresh(lid, RefreshRequest::NextFrame);
                    } else if let Some(at) = earliest_at {
                        ev.request_refresh(lid, RefreshRequest::At(at));
                    }
                    if latest_interaction != self.mouse_interaction {
                        self.mouse_interaction = latest_interaction;
                        let shape = cursor_shape_name(latest_interaction).to_owned();
                        for pointer in ev.get_pointers() {
                            ev.append_return_data(ReturnData::RequestSetCursorShape((
                                shape.clone(),
                                pointer,
                            )));
                        }
                    }
                }
            }
        }

        self.run_update(ev);
    }

    fn handle_window_message(&mut self, msg: &layershellev::DispatchMessage) {
        use layershellev::DispatchMessage as DM;

        let Some(event) = (match msg {
            DM::MouseLeave => {
                self.mouse_on_surface = false;
                if self.active_touches.is_empty() {
                    self.cursor_pos = None;
                }
                Some(IcedEvent::Mouse(mouse::Event::CursorLeft))
            }
            DM::MouseEnter {
                surface_x,
                surface_y,
                ..
            } => {
                self.mouse_on_surface = true;
                self.cursor_pos = Some(Point::new(*surface_x as f32, *surface_y as f32));
                Some(IcedEvent::Mouse(mouse::Event::CursorEntered))
            }
            DM::MouseMotion {
                surface_x,
                surface_y,
                ..
            } => {
                let pos = Point::new(*surface_x as f32, *surface_y as f32);
                self.mouse_on_surface = true;
                self.cursor_pos = Some(pos);
                Some(IcedEvent::Mouse(mouse::Event::CursorMoved { position: pos }))
            }
            DM::MouseButton { state, button, .. } => {
                let btn = match *button {
                    272 => mouse::Button::Left,
                    273 => mouse::Button::Right,
                    274 => mouse::Button::Middle,
                    275 => mouse::Button::Back,
                    276 => mouse::Button::Forward,
                    other => mouse::Button::Other(other as u16),
                };
                match state {
                    WEnum::Value(ButtonState::Pressed) => {
                        Some(IcedEvent::Mouse(mouse::Event::ButtonPressed(btn)))
                    }
                    WEnum::Value(ButtonState::Released) => {
                        Some(IcedEvent::Mouse(mouse::Event::ButtonReleased(btn)))
                    }
                    _ => None,
                }
            }
            DM::TouchDown { id, x, y, .. } => {
                let pos = Point::new(*x as f32, *y as f32);
                self.active_touches.insert(*id as u64);
                self.cursor_pos = Some(pos);
                Some(IcedEvent::Touch(touch::Event::FingerPressed {
                    id: touch::Finger(*id as u64),
                    position: pos,
                }))
            }
            DM::TouchMotion { id, x, y, .. } => {
                let pos = Point::new(*x as f32, *y as f32);
                self.active_touches.insert(*id as u64);
                self.cursor_pos = Some(pos);
                Some(IcedEvent::Touch(touch::Event::FingerMoved {
                    id: touch::Finger(*id as u64),
                    position: pos,
                }))
            }
            DM::TouchUp { id, x, y, .. } => {
                let pos = Point::new(*x as f32, *y as f32);
                Some(IcedEvent::Touch(touch::Event::FingerLifted {
                    id: touch::Finger(*id as u64),
                    position: pos,
                }))
            }
            DM::TouchCancel { id, x, y } => {
                let pos = Point::new(*x as f32, *y as f32);
                Some(IcedEvent::Touch(touch::Event::FingerLost {
                    id: touch::Finger(*id as u64),
                    position: pos,
                }))
            }
            DM::PreferredScale { scale_float, .. } => {
                self.scale_factor = *scale_float;
                None
            }
            _ => None,
        }) else {
            return;
        };

        self.iced_events.push(event);
    }

    fn init_compositor(
        &mut self,
        window: Arc<WindowWrapper>,
        display: layershellev::DisplayWrapper,
    ) -> Result<(), String> {
        let shell = Shell::new(self.proxy.clone());
        let compositor = self
            .runtime
            .block_on(LayerCompositor::new(
                self.compositor_settings,
                display,
                window,
                shell,
            ))
            .map_err(|err| {
                format!("cannot create iced compositor (neither wgpu nor tiny-skia): {err}")
            })?;
        let is_gpu = compositor.information().backend != "tiny-skia";
        self.is_gpu = is_gpu;
        self.renderer = Some(compositor.create_renderer());
        self.compositor = Some(compositor);
        self.report_render_caps(true);
        Ok(())
    }
}

pub fn run<S, U, V, Sub, Style>(cfg: HostConfig<S, U, V, Sub, Style>) -> Result<(), String>
where
    S: 'static,
    U: Fn(&mut S, Message) -> iced::Task<Message> + 'static,
    V: for<'a> Fn(&'a S) -> iced::Element<'a, Message> + 'static,
    Sub: Fn(&S) -> iced::Subscription<Message> + 'static,
    Style: Fn(&S, &iced::Theme) -> iced::theme::Style + 'static,
{
    let (sender, receiver) = channel::<HostAction>();
    let proxy = LayerProxy { sender };
    let executor = iced_futures::backend::default::Executor::new()
        .map_err(|err| format!("failed to create executor: {err}"))?;
    let mut runtime: HostRuntime<iced_futures::backend::default::Executor> =
        Runtime::new(executor, proxy.clone());

    let prefers_gpu = prefers_gpu_backend();
    let (init_height, init_margin) = initial_surface_layout(prefers_gpu);

    let last_hints = Arc::new(Mutex::new(FrameHints::default()));
    let program = BridgeProgram {
        hints: cfg.hints,
        last_hints: last_hints.clone(),
        boot: cfg.boot,
        update: cfg.update,
        view: cfg.view,
        subscription: cfg.subscription,
        style: cfg.style,
    };
    let (application, task) = runtime.enter(|| Instance::new(program));
    if let Some(stream) = iced_runtime::task::into_stream(task) {
        runtime.run(stream);
    }
    runtime.track(iced_futures::subscription::into_recipes(
        runtime.enter(|| application.subscription().map(Action::Output)),
    ));

    let connection = Connection::connect_to_env()
        .map_err(|err| format!("failed to connect to Wayland display: {err}"))?;
    let start_mode = resolve_start_mode(&connection, &cfg.output);
    if prefers_gpu {
        crate::backdrop::prefetch("GLASSKEY_NO_CAPTURE");
    }

    // CRITICAL: Layer::Overlay, KeyboardInteractivity::None, ExclusiveZone(0).
    let ev: WindowState<IcedId> = WindowState::new(cfg.namespace)
        .with_start_mode(start_mode)
        .with_use_display_handle(true)
        .with_events_transparent(false)
        .with_option_size(Some((0, init_height)))
        .with_layer(Layer::Overlay)
        .with_anchor(Anchor::Bottom | Anchor::Left | Anchor::Right)
        .with_exclusive_zone(0)
        .with_margin(init_margin)
        .with_keyboard_interacivity(KeyboardInteractivity::None)
        .with_connection(Some(layershellev::WithConnection::Value(connection)))
        .build()
        .map_err(|err| format!("failed to create layer-shell surface: {err}"))?;

    let compositor_settings = iced_graphics::Settings {
        default_font: iced::Font::DEFAULT,
        default_text_size: iced::Pixels(15.0),
        antialiasing: None,
        vsync: true,
    };

    let mut ctx = HostContext {
        application,
        runtime,
        proxy,
        compositor_settings,
        compositor: None,
        renderer: None,
        surface: None,
        wpviewport: None,
        last_buffer_scale: None,
        iced_id: IcedId::unique(),
        layer_id: None,
        window_size: Size::new(0, init_height),
        scale_factor: 1.0,
        cached_surface_dims: None,
        viewport: Viewport::with_physical_size(Size::new(1, init_height.max(1)), 1.0),
        ui_cache: None,
        cursor_pos: None,
        mouse_on_surface: false,
        active_touches: HashSet::new(),
        mouse_interaction: mouse::Interaction::None,
        effects: None,
        iced_events: Vec::new(),
        messages: Vec::new(),
        is_gpu: prefers_gpu,
        configured_layout_for_gpu: prefers_gpu,
        last_reported_size: None,
        init_failed: false,
        last_hints,
    };

    let init_error: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let init_error_cb = init_error.clone();

    let loop_result = ev.running_with_proxy(receiver, move |event, ev, lid| {
        let mut ret = ReturnData::None;
        let mut should_exit = ctx.init_failed;

        match event {
            LayerShellEvent::InitRequest => {
                ret = ReturnData::RequestBind;
            }
            LayerShellEvent::BindProvide(globals, qh) => {
                match globals.bind::<WlCompositor, _, _>(qh, 1..=1, ()) {
                    Ok(compositor) => {
                        ctx.effects = Some(WaylandEffects::bind(globals, qh, compositor));
                    }
                    Err(err) => {
                        if let Ok(mut slot) = init_error_cb.lock() {
                            *slot = Some(format!("could not bind wl_compositor: {err}"));
                        }
                        ctx.init_failed = true;
                        should_exit = true;
                    }
                }
            }
            LayerShellEvent::RequestMessages(ref msg) => {
                if ctx.init_failed {
                    should_exit = true;
                } else if matches!(msg, layershellev::DispatchMessage::RequestRefresh { .. }) {
                    if ctx.compositor.is_none()
                        && let Some(ls_win) = lid.and_then(|id| ev.get_unit_with_id(id))
                    {
                        let wrapper = Arc::new(ls_win.gen_wrapper());
                        let display = ev.display_wrapper();
                        match ctx.init_compositor(wrapper, display) {
                            Ok(()) => {
                                if let Some(id) = lid {
                                    ctx.handle_refresh(ev, id);
                                }
                            }
                            Err(err) => {
                                if let Ok(mut slot) = init_error_cb.lock() {
                                    *slot = Some(err);
                                }
                                ctx.init_failed = true;
                                should_exit = true;
                            }
                        }
                    } else if let Some(id) = lid {
                        ctx.handle_refresh(ev, id);
                    }
                } else if matches!(msg, layershellev::DispatchMessage::Closed) {
                    should_exit = true;
                } else {
                    ctx.handle_window_message(msg);
                }
            }
            LayerShellEvent::UserEvent(action) if !ctx.init_failed => {
                ctx.handle_action(ev, action, &mut should_exit);
            }
            LayerShellEvent::NormalDispatch if !ctx.init_failed => {
                ctx.handle_normal_dispatch(ev);
            }
            _ => {}
        }

        if should_exit {
            ReturnData::RequestExit
        } else {
            ret
        }
    });

    if let Some(err) = init_error.lock().ok().and_then(|mut slot| slot.take()) {
        return Err(err);
    }
    loop_result.map_err(|err| format!("layer-shell event loop error: {err}"))
}

fn cursor_shape_name(interaction: mouse::Interaction) -> &'static str {
    use mouse::Interaction;
    match interaction {
        Interaction::Pointer => Shape::Pointer.name(),
        Interaction::Text => Shape::Text.name(),
        Interaction::Grab => Shape::Grab.name(),
        Interaction::Grabbing => Shape::Grabbing.name(),
        Interaction::NotAllowed => Shape::NotAllowed.name(),
        Interaction::ResizingHorizontally => Shape::EwResize.name(),
        Interaction::ResizingVertically => Shape::NsResize.name(),
        _ => Shape::Default.name(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_rect_strips_stay_inside_dock_and_curve_corners() {
        let regions = DockRegions::for_backend(true);
        let (surf_h, margin) = initial_surface_layout(true);
        assert_eq!(margin, (0, 0, 0, 0));

        let dock = regions.dock_rect(1280, surf_h);
        assert_eq!(dock.x, 14);
        assert_eq!(1280 - (dock.x + dock.w), 14);
        assert_eq!(dock.y, theme::SHADOW_PAD_TOP as i32);
        assert_eq!(surf_h as i32 - (dock.y + dock.h), 14);
        assert_eq!(dock.h, theme::DOCK_HEIGHT as i32);
        assert_eq!(dock.r, theme::RADIUS_DOCK as i32);

        let strips = rounded_rect_strips(dock, 1280, surf_h as i32);
        assert!(!strips.is_empty());
        for s in &strips {
            assert!(s.x >= dock.x && s.x + s.w <= dock.x + dock.w);
            assert!(s.y >= dock.y && s.y + s.h <= dock.y + dock.h);
            assert!(s.w > 0 && s.h > 0);
        }

        // Top corner strip is narrower than the full-width middle band.
        let top_w: i32 = strips.iter().filter(|s| s.y == dock.y).map(|s| s.w).sum();
        let mid_w: i32 = strips
            .iter()
            .filter(|s| s.y <= dock.y + dock.h / 2 && s.y + s.h > dock.y + dock.h / 2)
            .map(|s| s.w)
            .sum();
        assert!(top_w > 0 && top_w < mid_w, "top_w={top_w}, mid_w={mid_w}");
    }

    #[test]
    fn cpu_fallback_layout_uses_compositor_margins_without_apron() {
        let (surf_h, margin) = initial_surface_layout(false);
        assert_eq!(surf_h, theme::DOCK_HEIGHT as u32);
        assert_eq!(margin, (0, 14, 14, 14));

        let dock = DockRegions::for_backend(false).dock_rect(1252, surf_h);
        assert_eq!(dock.x, 0);
        assert_eq!(dock.y, 0);
        assert_eq!(dock.w, 1252);
        assert_eq!(dock.h, theme::DOCK_HEIGHT as i32);
    }

    #[test]
    fn rounded_rect_strips_clips_and_handles_empty_rect() {
        let empty = RoundedRect {
            x: 0,
            y: 0,
            w: 0,
            h: 100,
            r: 16,
        };
        assert!(rounded_rect_strips(empty, 100, 100).is_empty());

        let rect = RoundedRect {
            x: -5,
            y: -5,
            w: 50,
            h: 50,
            r: 0,
        };
        let clipped = rounded_rect_strips(rect, 30, 20);
        assert_eq!(
            clipped,
            vec![Strip {
                x: 0,
                y: 0,
                w: 30,
                h: 20
            }]
        );
    }

    #[test]
    fn compute_viewport_metrics_rounds_fractional_and_snaps_without_viewport() {
        let (phys, scale) = compute_viewport_metrics(1280, 332, 1.25, true);
        assert_eq!(phys, Size::new(1600, 415));
        assert_eq!(scale, 1.25);

        let (phys_no_vp, scale_no_vp) = compute_viewport_metrics(1280, 292, 1.25, false);
        assert_eq!(phys_no_vp, Size::new(1280, 292));
        assert_eq!(scale_no_vp, 1.0);

        let (phys_no_vp_2x, scale_no_vp_2x) = compute_viewport_metrics(1280, 292, 1.75, false);
        assert_eq!(phys_no_vp_2x, Size::new(2560, 584));
        assert_eq!(scale_no_vp_2x, 2.0);
    }

    #[test]
    fn select_target_output_matches_connector_and_handheld_panels() {
        let target = OutputTarget::Connector("eDP-1".to_owned());
        let candidates = vec![
            (1u32, Some("HDMI-A-1".to_owned())),
            (2u32, Some("eDP-1".to_owned())),
            (3u32, None),
        ];
        let (matched, unused) = select_target_output(candidates, &target);
        assert_eq!(matched, Some(2));
        assert_eq!(unused, vec![1, 3]);

        let candidates = vec![
            (10u32, Some("HDMI-A-1".to_owned())),
            (20u32, Some("DP-1".to_owned())),
        ];
        let (matched, unused) = select_target_output(candidates, &target);
        assert_eq!(matched, None);
        assert_eq!(unused, vec![10, 20]);

        // Handheld matches eDP-/DSI-/LVDS- case-insensitively and returns the first match.
        let handheld = OutputTarget::Handheld;
        let candidates = vec![
            (1u32, Some("HDMI-A-1".to_owned())),
            (2u32, Some("edp-1".to_owned())),
            (3u32, Some("DSI-1".to_owned())),
        ];
        let (matched, unused) = select_target_output(candidates, &handheld);
        assert_eq!(matched, Some(2));
        assert_eq!(unused, vec![1, 3]);

        let (matched, unused) = select_target_output(
            vec![
                (1u32, Some("DP-2".to_owned())),
                (2u32, Some("dsi-0".to_owned())),
            ],
            &handheld,
        );
        assert_eq!(matched, Some(2));
        assert_eq!(unused, vec![1]);

        let (matched, unused) = select_target_output(
            vec![
                (1u32, Some("Virtual-1".to_owned())),
                (2u32, Some("lvds-1".to_owned())),
            ],
            &handheld,
        );
        assert_eq!(matched, Some(2));
        assert_eq!(unused, vec![1]);

        // External/virtual-only outputs return None so resolve_start_mode falls back to Active.
        let (matched, unused) = select_target_output(
            vec![
                (1u32, Some("HDMI-A-1".to_owned())),
                (2u32, Some("DP-1".to_owned())),
                (3u32, Some("Virtual-1".to_owned())),
                (4u32, Some("eDP1".to_owned())),
                (5u32, None),
            ],
            &handheld,
        );
        assert_eq!(matched, None);
        assert_eq!(unused, vec![1, 2, 3, 4, 5]);
    }
}
