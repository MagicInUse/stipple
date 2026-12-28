//! Draws a scene with wgpu. Used both by the window and by the offline renderer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytemuck::{Pod, Zeroable};

use crate::analysis::{Analysis, N, reach};
use crate::scenes::{Look, Vertex};
use crate::settings::Card;

const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SOUND_ROWS: usize = 2;
const SOUND_BYTES: u64 = (N * SOUND_ROWS * size_of::<f32>()) as u64;
/// DX12 only copies to a texture from such a place in a buffer. From anywhere else wgpu copies
/// through one more buffer, which it makes for the occasion.
const TEXTURE_DATA_ALIGNMENT: u64 = 512;
/// A driver that is this slow won't get any better from waiting longer.
const PATIENCE: Duration = Duration::from_secs(1);
/// The shader lets no pixel of the picture get brighter than this.
const BRIGHTEST: f32 = 8.0;
/// The picture counts as black once the sums say so for this many frames. They are done here
/// with more digits than the picture has, so it can be a frame or two behind.
const BLACK_AFTER: u32 = 30;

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
    pub card: Card,
    name: String,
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
    /// Takes what changes every frame to the GPU.
    ///
    /// `Queue::write_buffer` and `write_texture` make a buffer for every write and throw it away
    /// afterwards. Intel's driver 30.0.101.1298 loses about 100 bytes of memory each time, which
    /// came to 60 MB per hour of music. The belt keeps its buffers and uses them again.
    uploads: wgpu::util::StagingBelt,
    upload_room: u64,
    /// The last two frames that were sent off, the older one first.
    submitted: [Option<wgpu::SubmissionIndex>; 2],
    pictures: Option<Pictures>,
    /// No pixel of the picture is brighter than this, and for how many frames that has been nothing.
    brightest: f32,
    black_frames: u32,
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

    /// The graphics card and the way it is used, for people to read.
    pub fn description(&self) -> String {
        let way = match self.backend {
            wgpu::Backends::DX12 => "DirectX 12",
            wgpu::Backends::VULKAN => "Vulkan",
            wgpu::Backends::GL => "OpenGL",
            _ => "another way",
        };
        format!("{} ({way})", self.name)
    }

    pub fn new(instance: &wgpu::Instance, surface: Option<&wgpu::Surface>, card: Card) -> Result<(Self, wgpu::Adapter), String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            // This runs all day, so prefer the frugal GPU where there are two, unless told otherwise.
            power_preference: match card {
                Card::Auto | Card::Frugal => wgpu::PowerPreference::LowPower,
                Card::Fast => wgpu::PowerPreference::HighPerformance,
            },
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
        Ok((Self { device, queue, software, backend, card, name: info.name, lost }, adapter))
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
        let upload_room = 1 << 16;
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
            uploads: wgpu::util::StagingBelt::new(device.clone(), upload_room),
            upload_room,
            submitted: [None, None],
            pictures: None,
            brightest: 0.0,
            black_frames: 0,
            layout,
        }
    }

    /// Lets go of the picture while nothing is shown: it takes tens of MB at full size. The next
    /// frame starts from black.
    pub fn rest(&mut self, gpu: &Gpu) {
        if self.pictures.take().is_some() {
            // It only goes once the frames that used it are known to be done.
            wait_for(gpu, self.submitted[1].take());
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
            // New textures are black.
            (self.brightest, self.black_frames) = (0.0, BLACK_AFTER);
        }
        self.pictures.as_mut().unwrap()
    }

    /// Starts a frame, which `submit` sends off.
    pub fn start(&mut self, gpu: &Gpu) -> wgpu::CommandEncoder {
        // wgpu records a frame with things it uses again once the GPU is done with them. While they
        // are busy it makes more, which take over 1 MB each on DX12 and stay for good, so let the
        // GPU finish the frame before the last one first.
        wait_for(gpu, self.submitted[0].take());
        gpu.device.create_command_encoder(&Default::default())
    }

    pub fn submit(&mut self, gpu: &Gpu, encoder: wgpu::CommandEncoder) {
        let index = gpu.queue.submit([encoder.finish()]);
        self.submitted = [self.submitted[1].take(), Some(index)];
    }

    /// Draws one frame into `target`, below as many empty rows as `top` says. The moving picture is computed at up to `max_lines` rows
    /// and scaled; bars are always drawn at full resolution.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        top: u32,
        frame: &Frame,
        strokes: &[Vertex],
        audio: &Analysis,
        max_lines: u32,
    ) {
        let [width, height] = frame.size;
        let lines = (height as u32).clamp(64, max_lines);
        let columns = ((width / height * lines as f32).round() as u32).clamp(64, 8192);

        let stroke_bytes: &[u8] = bytemuck::cast_slice(strokes);
        // One buffer takes all of a frame, so that two of them can take turns.
        let needed = SOUND_BYTES + TEXTURE_DATA_ALIGNMENT + size_of::<Frame>() as u64 + stroke_bytes.len() as u64;
        if needed > self.upload_room {
            self.upload_room = needed.next_power_of_two();
            self.uploads = wgpu::util::StagingBelt::new(gpu.device.clone(), self.upload_room);
        }
        let mut rows = [0.0f32; N * SOUND_ROWS];
        rows[..N].copy_from_slice(&audio.spectrum);
        rows[N..].copy_from_slice(&audio.peaks);
        // Bars and flames get as high as they are pushed.
        rows.iter_mut().for_each(|level| *level = reach(*level, audio.force));
        let place = self.uploads.allocate(
            wgpu::BufferSize::new(SOUND_BYTES).unwrap(),
            wgpu::BufferSize::new(TEXTURE_DATA_ALIGNMENT).unwrap(),
        );
        place.get_mapped_range_mut().expect("write the sound").copy_from_slice(bytemuck::cast_slice(&rows));
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: place.buffer(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: place.offset(),
                    bytes_per_row: Some(N as u32 * 4),
                    rows_per_image: None,
                },
            },
            self.sound.as_image_copy(),
            self.sound.size(),
        );
        let size = wgpu::BufferSize::new(size_of::<Frame>() as u64).unwrap();
        self.uploads.write_buffer(encoder, &self.uniforms, 0, size).copy_from_slice(bytemuck::bytes_of(frame));
        if strokes.len() > self.vertex_room {
            self.vertex_room = strokes.len().next_power_of_two();
            self.vertices = vertex_buffer(&gpu.device, self.vertex_room);
        }
        if let Some(size) = wgpu::BufferSize::new(stroke_bytes.len() as u64) {
            self.uploads.write_buffer(encoder, &self.vertices, 0, size).copy_from_slice(stroke_bytes);
        }

        self.pictures(gpu, (columns, lines));
        // Warping only moves, blurs and dims what is there. Where nothing is drawn, as in the
        // equalizer, that soon leaves a black picture, and warping black is work for nothing.
        let was_black = self.black_frames >= BLACK_AFTER;
        let step = frame.dt * 60.0;
        let left = self.brightest * frame.look.decay.powf(step) - frame.look.fade * step;
        self.brightest = match !strokes.is_empty() || frame.look.fuel > 0.0 {
            true => BRIGHTEST,
            false if left <= 0.0 => 0.0,
            false => BRIGHTEST.min(left),
        };
        self.black_frames = if self.brightest == 0.0 { self.black_frames.saturating_add(1) } else { 0 };

        let pictures = self.pictures.as_mut().unwrap();
        if !(was_black && self.brightest == 0.0) {
            let old = pictures.newest;
            pictures.newest = 1 - old;
            let mut pass = begin(encoder, &pictures.views[pictures.newest]);
            pass.set_pipeline(&self.warp);
            pass.set_bind_group(0, &pictures.groups[old], &[]);
            pass.draw(0..3, 0..1);
            if !strokes.is_empty() {
                pass.set_pipeline(&self.stroke);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.draw(0..strokes.len() as u32, 0..1);
            }
        }
        {
            let mut pass = begin(encoder, target);
            pass.set_viewport(0.0, top as f32, frame.size[0], frame.size[1], 0.0, 1.0);
            pass.set_pipeline(&self.present);
            pass.set_bind_group(0, &pictures.groups[pictures.newest], &[]);
            pass.draw(0..3, 0..1);
        }
        // The buffers come back for the frame after next, once this one is on its way.
        self.uploads.finish_and_recall_on_submit(encoder);
    }
}

/// Waits until the GPU is done with a frame, on DX12 only. With Vulkan this ends the program if the
/// device was lost, while DX12 calls everything on a lost device done.
fn wait_for(gpu: &Gpu, frame: Option<wgpu::SubmissionIndex>) {
    if frame.is_some() && gpu.backend == wgpu::Backends::DX12 {
        let _ = gpu.device.poll(wgpu::PollType::Wait { submission_index: frame, timeout: Some(PATIENCE) });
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
