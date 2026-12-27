//! `stipple --render <scene|all> <seconds> <width> <height>` writes raw RGBA frames of the demo
//! track to stdout at 60 fps, for checking scenes and making preview clips without a window. The path
//! of a settings.json after that gives them its motion and colours.

use std::io::Write;

use crate::analysis::{Analysis, HISTORY};
use crate::audio::{DEMO_RATE, DemoTrack};
use crate::gpu::{Gpu, Renderer, backends, instance};
use crate::scenes::{Stage, all};
use crate::settings::Settings;

pub fn run(args: &[String]) -> Result<(), String> {
    let usage = "usage: stipple --render <scene|all> <seconds> <width> <height> [settings.json]";
    let (args, settings) = match args {
        [args @ .., path] if args.len() == 4 => (args, Settings::read(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)),
        _ => (args, Settings::default()),
    };
    let [name, seconds, width, height] = args else { return Err(usage.into()) };
    let number = |s: &String| s.parse::<u32>().map_err(|_| usage.to_string());
    let (seconds, width, height) = (number(seconds)?, number(width)?, number(height)?);
    let scenes: Vec<_> = all().filter(|s| name == "all" || s.name() == name).collect();
    let first = *scenes.first().ok_or_else(|| {
        format!("no such scene; pick one of: {}", all().map(|s| s.name()).collect::<Vec<_>>().join(", "))
    })?;

    let (gpu, _) = Gpu::new(&instance(backends()[0], None), None, crate::settings::Card::Auto)?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&gpu, format);
    let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let stride = (width * 4).next_multiple_of(256);
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (stride * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut stage = Stage::new(first, 7);
    let mut track = DemoTrack::new();
    let mut samples = vec![[0.0; 2]; HISTORY];
    let mut audio = Analysis::new();
    (audio.force, audio.speed) = (settings.motion.force, settings.motion.speed);
    let dt = 1.0 / 60.0;
    let mut out = std::io::stdout().lock();
    for scene in scenes {
        stage.go_to(scene);
        for _ in 0..seconds * 60 {
            track.fill(&mut samples, (DEMO_RATE * dt) as usize);
            audio.update(&samples, DEMO_RATE, dt);
            let (frame, strokes) = stage.frame(&audio, [width as f32, height as f32], dt, 1.0, &settings.motion, &settings.colors);
            let mut encoder = renderer.start(&gpu);
            renderer.draw(&gpu, &mut encoder, &view, 0, &frame, strokes, &audio, 1080);
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
                },
                extent,
            );
            renderer.submit(&gpu, encoder);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
            {
                let data = readback.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
                for row in data.chunks(stride as usize) {
                    out.write_all(&row[..width as usize * 4]).map_err(|e| e.to_string())?;
                }
            }
            readback.unmap();
        }
    }
    Ok(())
}
