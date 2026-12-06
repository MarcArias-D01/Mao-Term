//! GPU renderer for Mao-Term.
//!
//! Knows nothing about terminals: it draws a grid of already-resolved cells.
//! See `docs/specs/renderer.md`.

mod color;
mod grid;
mod image;
mod quad;
mod ui;

use std::collections::HashMap;

use glyphon::{Cache, FontSystem, Resolution, SwashCache, TextAtlas, TextRenderer, Viewport};

pub use color::srgb_to_linear;
pub use grid::{CellMetrics, CellStyle, Cursor, CursorShape, FontLoader, GridCell, Rgb8};
pub use image::{ImageData, ImageDraw, ImageId};
pub use ui::{Align, IconFont, UiFrame, UiRect, UiText};

/// Identifies a terminal grid (one per pane).
pub type GridId = u64;

use grid::{Font, Grid};
use image::ImagePipeline;
use quad::QuadPipeline;
use ui::UiLayer;

/// Errors raised while creating or using the renderer.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("failed to create the GPU surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("no compatible GPU adapter found: {0}")]
    RequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("failed to open the GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("the GPU surface is not supported by the selected adapter")]
    UnsupportedSurface,
    #[error("the GPU surface was lost")]
    SurfaceLost,
}

/// What happened when a frame was requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    /// The frame was presented.
    Presented,
    /// The frame was skipped (window occluded, timeout); draw again when something changes.
    Skipped,
    /// The surface was reconfigured or recreated; request another frame now.
    Retry,
}

/// Options used when creating the [`Renderer`].
#[derive(Debug, Clone, Copy)]
pub struct RendererOptions {
    /// Prefer the integrated/low-power GPU (default) or the high-performance one.
    pub high_performance: bool,
    /// Wait for vsync (`Fifo`). Disabling it uses `Mailbox` when available.
    pub vsync: bool,
    /// Background opacity (0–1). Below 1 the surface is created with alpha
    /// (on Windows through DirectComposition) so the desktop / a system
    /// backdrop shows through; falls back to opaque if unsupported.
    pub opacity: f32,
    /// Theme tint of a translucent background, 0–1 (see [`Renderer::set_tint`]).
    pub tint: f32,
}

impl Default for RendererOptions {
    fn default() -> Self {
        Self {
            high_performance: false,
            vsync: true,
            opacity: 1.0,
            tint: 1.0,
        }
    }
}

/// Font to use for the grid.
#[derive(Debug, Clone)]
pub struct FontSpec {
    pub family: String,
    /// Size in points.
    pub size: f32,
    /// Display scale factor (1.0 = 96 DPI).
    pub scale: f32,
}

struct Text {
    font_system: FontSystem,
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    /// Terminal grid text.
    renderer: TextRenderer,
    /// UI text, one renderer per layer (drawn after that layer's rectangles).
    ui_renderers: Vec<TextRenderer>,
    ui: UiLayer,
}

/// Owns the wgpu device, the window surface and all render state.
pub struct Renderer {
    instance: wgpu::Instance,
    /// Recreates the surface target (the window) after a surface loss.
    surface_target: Box<dyn Fn() -> wgpu::SurfaceTarget<'static>>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    srgb: bool,
    /// Effective background opacity (1 if the surface has no alpha).
    opacity: f32,
    /// Theme tint of the translucent background (0–1).
    tint: f32,
    quads: QuadPipeline,
    images: ImagePipeline,
    text: Text,
    font: Font,
    grids: HashMap<GridId, Grid>,
    /// Quad instances for the current frame (reused).
    instances: Vec<f32>,
}

impl Renderer {
    /// Creates a renderer for `window` (typically an `Arc<winit::window::Window>`,
    /// which the surface keeps alive).
    ///
    /// `display` is the platform display connection (e.g. winit's `OwnedDisplayHandle`);
    /// it is required for GL on Wayland and harmless elsewhere.
    pub fn new<W, D>(
        window: W,
        display: D,
        size: (u32, u32),
        fonts: FontLoader,
        font: &FontSpec,
        options: RendererOptions,
    ) -> Result<Self, RenderError>
    where
        W: Into<wgpu::SurfaceTarget<'static>> + Clone + 'static,
        D: wgpu::wgt::WgpuHasDisplayHandle + Clone,
    {
        let started = std::time::Instant::now();
        let power_preference = if options.high_performance {
            wgpu::PowerPreference::HighPerformance
        } else {
            wgpu::PowerPreference::LowPower
        };

        // Try the preferred backend first, then let wgpu pick among all of them.
        // `WGPU_BACKEND` (applied by `with_env`) overrides both attempts.
        let attempts = preferred_backends();
        let mut attempt = 0;
        let (instance, surface, adapter) = loop {
            let backends = attempts[attempt];
            let mut desc =
                wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display.clone()));
            desc.backends = backends;
            if options.opacity < 1.0 {
                // A swapchain on a composition visual can be transparent.
                desc.backend_options.dx12.presentation_system =
                    wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual;
            }
            let instance = wgpu::Instance::new(desc.with_env());
            let surface = instance.create_surface(window.clone())?;
            let request = instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            });
            match pollster::block_on(request) {
                Ok(adapter) => break (instance, surface, adapter),
                Err(e) if attempt + 1 < attempts.len() => {
                    tracing::warn!(
                        ?backends,
                        "no adapter for preferred backend ({e}), trying others"
                    );
                    attempt += 1;
                }
                Err(e) => return Err(e.into()),
            }
        };
        let info = adapter.get_info();
        tracing::info!(
            name = %info.name,
            backend = ?info.backend,
            device_type = ?info.device_type,
            "selected GPU adapter"
        );

        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("mao-device"),
                required_limits:
                    wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            }))?;

        let mut config = surface
            .get_default_config(&adapter, size.0.max(1), size.1.max(1))
            .ok_or(RenderError::UnsupportedSurface)?;
        let caps = surface.get_capabilities(&adapter);
        config.present_mode =
            if !options.vsync && caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                wgpu::PresentMode::Mailbox
            } else {
                wgpu::PresentMode::Fifo
            };
        let mut opacity = 1.0;
        // Linux compositors take a surface with alpha at no cost, so it is
        // always requested there: opacity can then change live from 1 too, and
        // every window looks the same whatever opacity it started with. On
        // Windows a translucent swapchain needs a composition visual chosen at
        // creation, so only when asked for.
        if options.opacity < 1.0 || !cfg!(windows) {
            let alpha = [
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::CompositeAlphaMode::PostMultiplied,
            ]
            .into_iter()
            .find(|m| caps.alpha_modes.contains(m));
            match alpha {
                Some(mode) => {
                    config.alpha_mode = mode;
                    opacity = options.opacity.clamp(0.0, 1.0);
                }
                None => tracing::info!(
                    modes = ?caps.alpha_modes,
                    "surface has no alpha: translucency disabled"
                ),
            }
        }
        // Keep latency low: at most one frame queued ahead.
        config.desired_maximum_frame_latency = 1;
        tracing::debug!(format = ?config.format, present_mode = ?config.present_mode, alpha = ?config.alpha_mode, opacity, "surface configured");
        surface.configure(&device, &config);
        tracing::debug!(
            ms = started.elapsed().as_millis(),
            "startup: GPU device ready"
        );

        let quads = QuadPipeline::new(&device, config.format);
        let images = ImagePipeline::new(&device, config.format);

        let t = std::time::Instant::now();
        let mut font_system = fonts.finish();
        tracing::debug!(
            waited_ms = t.elapsed().as_millis(),
            "startup: font system ready"
        );
        let cache = Cache::new(&device);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, config.format);
        let viewport = Viewport::new(&device, &cache);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let ui_renderers = (0..ui::MAX_LAYERS)
            .map(|_| {
                TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None)
            })
            .collect();
        let ui = UiLayer::new(&font_system);
        let font = Font::new(&mut font_system, &font.family, font.size, font.scale);
        tracing::debug!(ms = t.elapsed().as_millis(), "startup: text pipeline ready");

        Ok(Self {
            instance,
            surface_target: Box::new(move || window.clone().into()),
            srgb: config.format.is_srgb(),
            opacity,
            tint: options.tint.clamp(0.0, 1.0),
            surface,
            device,
            queue,
            config,
            quads,
            images,
            text: Text {
                font_system,
                swash: SwashCache::new(),
                atlas,
                viewport,
                renderer: text_renderer,
                ui_renderers,
                ui,
            },
            font,
            grids: HashMap::new(),
            instances: Vec::new(),
        })
    }

    /// Current surface size in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Resizes the surface. Zero sizes (minimized window) are ignored.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == self.size() {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Background opacity in use (1 = opaque).
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Which icon font the UI can use (plain-symbol fallbacks when none).
    pub fn icon_font(&self) -> IconFont {
        self.text.ui.icon_font()
    }

    pub fn cell_metrics(&self) -> CellMetrics {
        self.font.cell
    }

    pub fn font_size(&self) -> f32 {
        self.font.size_pt()
    }

    /// Changes font size (points) and/or display scale. Returns the new cell metrics.
    pub fn set_font_size(&mut self, size_pt: f32, scale: f32) -> CellMetrics {
        self.font
            .set_size(&mut self.text.font_system, size_pt, scale);
        for grid in self.grids.values_mut() {
            grid.set_font(&self.font);
        }
        self.font.cell
    }

    /// Switches the grid font family (keeping size and scale).
    pub fn set_font_family(&mut self, family: &str) -> CellMetrics {
        let (size, scale) = (self.font.size_pt(), self.font.scale());
        self.font = Font::new(&mut self.text.font_system, family, size, scale);
        for grid in self.grids.values_mut() {
            grid.set_font(&self.font);
        }
        self.font.cell
    }

    /// The font family in use (after fallbacks).
    pub fn font_family(&self) -> Option<&str> {
        self.font.family()
    }

    /// Installed monospace font families, sorted.
    pub fn monospace_families(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .text
            .font_system
            .db()
            .faces()
            .filter(|f| f.monospaced)
            .filter_map(|f| f.families.first().map(|(n, _)| n.clone()))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }

    /// Whether the surface has alpha (opacity can change at runtime).
    pub fn translucency_available(&self) -> bool {
        self.config.alpha_mode != wgpu::CompositeAlphaMode::Opaque
    }

    /// Changes the background opacity. Only possible when the surface was
    /// created translucent (opacity < 1 at startup); returns whether it applied.
    pub fn set_opacity(&mut self, opacity: f32) -> bool {
        if self.config.alpha_mode == wgpu::CompositeAlphaMode::Opaque {
            return false;
        }
        // Applied when quads are collected: no row needs rebuilding.
        self.opacity = opacity.clamp(0.0, 1.0);
        true
    }

    /// How the translucent background is colored: 0 = plain opacity (theme
    /// color × opacity), 1 = full theme color added over the dimmed desktop
    /// (premultiplied "luminous" color: dark backdrops keep the theme color).
    pub fn set_tint(&mut self, tint: f32) {
        self.tint = tint.clamp(0.0, 1.0);
    }

    /// Places grid `id` (created on first use) at `origin` with the given size in
    /// cells; its text is clipped to `clip` = `[x, y, w, h]` in pixels.
    pub fn set_grid_layout(
        &mut self,
        id: GridId,
        origin: (f32, f32),
        cols: usize,
        rows: usize,
        clip: [f32; 4],
    ) {
        self.grids
            .entry(id)
            .or_insert_with(Grid::new)
            .set_layout(origin, cols, rows, clip);
    }

    /// Forgets a grid (its pane was closed).
    pub fn remove_grid(&mut self, id: GridId) {
        self.grids.remove(&id);
    }

    /// Marks every row of a grid for redraw (e.g. when its pane becomes visible again).
    pub fn invalidate_grid(&mut self, id: GridId) {
        if let Some(grid) = self.grids.get_mut(&id) {
            grid.mark_all_dirty();
        }
    }

    /// Largest image side the GPU accepts.
    pub fn max_texture_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Uploads (or replaces) image `id` from its mipmap chain (level 0 first).
    pub fn set_image(&mut self, id: ImageId, levels: &[ImageData<'_>]) {
        self.images.upload(&self.device, &self.queue, id, levels);
    }

    /// Frees image `id`'s GPU memory.
    pub fn remove_image(&mut self, id: ImageId) {
        self.images.remove(id);
    }

    /// Replaces the contents of one row of grid `id`.
    pub fn set_row(&mut self, id: GridId, row: usize, cells: impl IntoIterator<Item = GridCell>) {
        if let Some(grid) = self.grids.get_mut(&id) {
            grid.set_row(row, cells);
        }
    }

    pub fn set_cursor(&mut self, id: GridId, cursor: Option<Cursor>) {
        if let Some(grid) = self.grids.get_mut(&id) {
            grid.set_cursor(cursor);
        }
    }

    /// Renders one frame: `background` (sRGB) clear, then the listed grids,
    /// then the images, then the UI layer on top.
    pub fn render(
        &mut self,
        background: Rgb8,
        visible_grids: &[GridId],
        images: &[ImageDraw],
        ui: &UiFrame,
    ) -> Result<FrameOutcome, RenderError> {
        // A suboptimal frame is still presented; the surface is reconfigured
        // only after that, since wgpu refuses `configure` while a frame is held.
        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(FrameOutcome::Retry);
            }
            other @ (wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation) => {
                tracing::trace!(status = ?std::mem::discriminant(&other), "frame skipped");
                return Ok(FrameOutcome::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                // Happens e.g. after a driver reset or display change: rebuild the surface.
                tracing::warn!("GPU surface lost, recreating it");
                self.surface = self
                    .instance
                    .create_surface((self.surface_target)())
                    .map_err(|_| RenderError::SurfaceLost)?;
                self.surface.configure(&self.device, &self.config);
                for grid in self.grids.values_mut() {
                    grid.mark_all_dirty();
                }
                return Ok(FrameOutcome::Retry);
            }
        };

        let (width, height) = self.size();
        let Text {
            font_system,
            swash,
            atlas,
            viewport,
            renderer,
            ui_renderers,
            ui: ui_layer,
        } = &mut self.text;

        // Grids: reshape dirty rows, gather quads. UI quads come after them.
        self.instances.clear();
        for id in visible_grids {
            if let Some(grid) = self.grids.get_mut(id) {
                grid.update(font_system, &self.font, background, self.srgb);
                grid.collect_quads(&self.font, self.srgb, self.opacity, &mut self.instances);
            }
        }
        let grid_quads = (self.instances.len() / quad::FLOATS_PER_QUAD) as u32;
        let starts = ui_layer.update(
            font_system,
            self.font.family(),
            ui,
            self.srgb,
            self.opacity,
            &mut self.instances,
        );
        // Quad range of each UI layer.
        let all_quads = (self.instances.len() / quad::FLOATS_PER_QUAD) as u32;
        let layer_ranges: Vec<std::ops::Range<u32>> = starts
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let end = starts
                    .get(i + 1)
                    .map_or(all_quads, |e| (*e / quad::FLOATS_PER_QUAD) as u32);
                (*s / quad::FLOATS_PER_QUAD) as u32..end
            })
            .collect();
        self.quads
            .prepare(&self.device, &self.queue, (width, height), &self.instances);
        self.images
            .prepare(&self.device, &self.queue, (width, height), images);

        viewport.update(&self.queue, Resolution { width, height });
        let grids = &self.grids;
        let font = &self.font;
        let grid_areas = visible_grids
            .iter()
            .filter_map(|id| grids.get(id))
            .flat_map(|grid| grid.text_areas(font));
        if let Err(e) = renderer.prepare(
            &self.device,
            &self.queue,
            font_system,
            atlas,
            viewport,
            grid_areas,
            swash,
        ) {
            tracing::error!("grid text prepare failed: {e}");
        }
        let layers = ui.layers();
        for (level, text_renderer) in ui_renderers.iter_mut().enumerate() {
            let areas = layers
                .get(level)
                .into_iter()
                .flat_map(|layer| ui_layer.text_areas(layer));
            if let Err(e) = text_renderer.prepare(
                &self.device,
                &self.queue,
                font_system,
                atlas,
                viewport,
                areas,
                swash,
            ) {
                tracing::error!(level, "UI text prepare failed: {e}");
            }
        }

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let [r, g, b, _] = color::to_target(background, self.srgb);
        // Premultiplied clear: the backdrop, dimmed by `1 - a`, shows through.
        // The color goes from `theme × a` (plain opacity, tint 0) to the full
        // theme color (tint 1): result = color + (1 - a) × desktop.
        let a = self.opacity;
        let k = a + (1.0 - a) * self.tint;
        let (r, g, b) = (r * k, g * k, b * k);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(r),
                            g: f64::from(g),
                            b: f64::from(b),
                            a: f64::from(a),
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.quads.draw(&mut pass, 0..grid_quads);
            if let Err(e) = renderer.render(atlas, viewport, &mut pass) {
                tracing::error!("grid text render failed: {e}");
            }
            self.images.draw(&mut pass, (width, height), images);
            for (range, text_renderer) in layer_ranges.iter().zip(ui_renderers.iter()) {
                self.quads.draw(&mut pass, range.clone());
                if let Err(e) = text_renderer.render(atlas, viewport, &mut pass) {
                    tracing::error!("UI text render failed: {e}");
                }
            }
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(frame);
        atlas.trim();
        if suboptimal {
            self.surface.configure(&self.device, &self.config);
        }
        Ok(FrameOutcome::Presented)
    }
}

/// Backends to try, in order. On Windows DX12 initializes noticeably faster
/// than Vulkan (~120 ms vs ~170 ms on an Intel iGPU), which dominates startup.
fn preferred_backends() -> &'static [wgpu::Backends] {
    const ALL: wgpu::Backends = wgpu::Backends::PRIMARY.union(wgpu::Backends::GL);
    if cfg!(windows) {
        &[wgpu::Backends::DX12, ALL]
    } else {
        &[ALL]
    }
}
