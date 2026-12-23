//! Draws a scene with wgpu. Used both by the window and by the offline renderer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytemuck::{Pod, Zeroable};

use crate::analysis::{Analysis, N};
use crate::scenes::{Look, Vertex};

const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SOUND_ROWS: usize = 2;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Frame {
    pub size: [f32; 2],
    pub time: f32,
    pub dt: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub volume: f32,
    pub beat: f32,
    /// Time that runs faster while the music is loud.
    pub flow: f32,
    pub bar_count: f32,
    pub brightness: f32,
    pub fold_count: f32,
    pub cycle: f32,
    pub pad: [f32; 2],
    pub look: Look,
}

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The processor does all the drawing, so go easy on it.
    pub software: bool,
    /// What it draws with, to go back to after a loss.
    pub backend: wgpu::Backends,
    lost: Arc<AtomicBool>,
}

pub struct Renderer {
    layout: wgpu::BindGroupLayout,
    warp: wgpu::RenderPipeline,
    stroke: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    vertices: wgpu::Buffer,
    vertex_room: usize,
    sound: wgpu::Texture,
    sound_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    pictures: Option<Pictures>,
}

/// The picture is kept in two textures: read last frame's, write this frame's, swap.
struct Pictures {
    size: (u32, u32),
    views: [wgpu::TextureView; 2],
    groups: [wgpu::BindGroup; 2],
    newest: usize,
}

/// Backends to try in order. STIPPLE_BACKEND=vulkan, dx12 or gl forces one.
///
/// DX12 goes first on Windows because trying Vulkan is not safe there: wgpu 30.0.2 creates an
/// empty descriptor pool for every device, and Intel drivers from before Vulkan 1.3.215 crash
/// the whole process on that, so there is no error to fall back from (gfx-rs/wgpu#9845).
pub fn backends() -> Vec<wgpu::Backends> {
    match std::env::var("STIPPLE_BACKEND").as_deref() {
        Ok("vulkan") => vec![wgpu::Backends::VULKAN],
        Ok("dx12") => vec![wgpu::Backends::DX12],
        Ok("gl") => vec![wgpu::Backends::GL],
        _ if cfg!(target_os = "linux") => vec![wgpu::Backends::VULKAN, wgpu::Backends::GL],
        _ if cfg!(windows) => vec![wgpu::Backends::DX12, wgpu::Backends::VULKAN],
        _ => vec![wgpu::Backends::all()],
    }
}

/// OpenGL has to know the display it will draw to.
pub fn instance(backends: wgpu::Backends, display: Option<winit::event_loop::OwnedDisplayHandle>) -> wgpu::Instance {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    if let Some(display) = display {
        descriptor = descriptor.with_display_handle(Box::new(display));
    }
    wgpu::Instance::new(descriptor)
}

impl Gpu {
    /// The driver restarted, was updated or gave up, so nothing made with this device works anymore.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub fn give_up(&self) {
        self.lost.store(true, Ordering::Release);
    }

    pub fn new(instance: &wgpu::Instance, surface: Option<&wgpu::Surface>) -> Result<(Self, wgpu::Adapter), String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            // This runs all day, so prefer the frugal GPU where there are two.
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: surface,
            ..Default::default()
        }))
        .map_err(|e| format!("no usable graphics adapter: {e}"))?;
        log::info!("graphics: {:?}", adapter.get_info());
        // Older OpenGL has no compute shaders, and we don't use them, so don't insist on them.
        let needs = match adapter.get_info().backend {
            wgpu::Backend::Gl => wgpu::Limits::downlevel_webgl2_defaults(),
            _ => wgpu::Limits::downlevel_defaults(),
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("stipple"),
            required_limits: wgpu::Limits {
                // DX12 sets this many slots aside up front, a million by default, which costs
                // tens of MB of system memory on integrated graphics. We use a few dozen.
                max_non_sampler_bindings: 4096,
                ..needs.using_resolution(adapter.limits())
            },
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("could not start the graphics device: {e}"))?;
        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let lost = lost.clone();
            move |_, _| lost.store(true, Ordering::Release)
        });
        device.on_uncaptured_error({
            let lost = lost.clone();
            // What is made with a lost device is broken too, and says so. Other errors are real ones.
            Arc::new(move |error| {
                if !lost.load(Ordering::Acquire) {
                    panic!("graphics error: {error}");
                }
            })
        });
        let info = adapter.get_info();
        let (software, backend) = (info.device_type == wgpu::DeviceType::Cpu, info.backend.into());
        Ok((Self { device, queue, software, backend, lost }, adapter))
    }
}

impl Renderer {
    pub fn new(gpu: &Gpu, output: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let texture_entry = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1, false),
                texture_entry(2, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |vs, fs, format, blend, buffers: &[Option<wgpu::VertexBufferLayout>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // Keeping the brighter value lets line segments overlap without bright joints.
        let brightest = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let stroke_buffer = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32, 3 => Float32x3],
        };
        let sound = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sound"),
            size: wgpu::Extent3d { width: N as u32, height: SOUND_ROWS as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let vertex_room = 6 * 2048;
        Self {
            warp: pipeline("vs_screen", "fs_warp", PICTURE_FORMAT, None, &[]),
            stroke: pipeline(
                "vs_stroke",
                "fs_stroke",
                PICTURE_FORMAT,
                Some(wgpu::BlendState { color: brightest, alpha: brightest }),
                &[Some(stroke_buffer)],
            ),
            present: pipeline("vs_screen", "fs_present", output, None, &[]),
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("frame"),
                size: size_of::<Frame>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            vertices: vertex_buffer(device, vertex_room),
            vertex_room,
            sound_view: sound.create_view(&Default::default()),
            sound,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::MirrorRepeat,
                address_mode_v: wgpu::AddressMode::MirrorRepeat,
                ..Default::default()
            }),
            pictures: None,
            layout,
        }
    }

    fn pictures(&mut self, gpu: &Gpu, size: (u32, u32)) -> &mut Pictures {
        if self.pictures.as_ref().is_none_or(|p| p.size != size) {
            let views = [0, 1].map(|_| {
                gpu.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("picture"),
                        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: PICTURE_FORMAT,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            });
            let groups = [0, 1].map(|i: usize| {
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("scene"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.uniforms.as_entire_binding() },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&self.sound_view),
                        },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[i]) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                })
            });
            self.pictures = Some(Pictures { size, views, groups, newest: 0 });
        }
        self.pictures.as_mut().unwrap()
    }

    /// Draws one frame into `target`. The moving picture is computed at up to `max_lines` rows
    /// and scaled; bars are always drawn at full resolution.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        frame: &Frame,
        strokes: &[Vertex],
        audio: &Analysis,
        max_lines: u32,
    ) {
        let [width, height] = frame.size;
        let lines = (height as u32).clamp(64, max_lines);
        let columns = ((width / height * lines as f32).round() as u32).clamp(64, 8192);

        gpu.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(frame));
        let mut rows = [0.0f32; N * SOUND_ROWS];
        rows[..N].copy_from_slice(&audio.spectrum);
        rows[N..].copy_from_slice(&audio.peaks);
        gpu.queue.write_texture(
            self.sound.as_image_copy(),
            bytemuck::cast_slice(&rows),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(N as u32 * 4), rows_per_image: None },
            self.sound.size(),
        );
        if strokes.len() > self.vertex_room {
            self.vertex_room = strokes.len().next_power_of_two();
            self.vertices = vertex_buffer(&gpu.device, self.vertex_room);
        }
        gpu.queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(strokes));

        self.pictures(gpu, (columns, lines));
        let pictures = self.pictures.as_mut().unwrap();
        let old = pictures.newest;
        let new = 1 - old;
        pictures.newest = new;
        {
            let mut pass = begin(encoder, &pictures.views[new]);
            pass.set_pipeline(&self.warp);
            pass.set_bind_group(0, &pictures.groups[old], &[]);
            pass.draw(0..3, 0..1);
            if !strokes.is_empty() {
                pass.set_pipeline(&self.stroke);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.draw(0..strokes.len() as u32, 0..1);
            }
        }
        let mut pass = begin(encoder, target);
        pass.set_pipeline(&self.present);
        pass.set_bind_group(0, &pictures.groups[new], &[]);
        pass.draw(0..3, 0..1);
    }
}

fn vertex_buffer(device: &wgpu::Device, room: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("strokes"),
        size: (room * size_of::<Vertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn begin<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}
