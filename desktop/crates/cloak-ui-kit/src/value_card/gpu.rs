//! GPUI Kit accepts BGRA images on all platforms. Keep submission, readback and
//! contour construction off its UI thread. Only one target is needed per app.
use gpui_kit::RenderImage;
use image::{Frame, GrayImage, RgbaImage, imageops};
use std::sync::{LazyLock, Mutex};
use wgpu::*;

pub(super) const SIDE: u32 = 512;
const SIZE: Extent3d = Extent3d {
    width: SIDE,
    height: SIDE,
    depth_or_array_layers: 1,
};
const ROW: u32 = SIDE * 4;

struct Renderer {
    device: Device,
    queue: Queue,
    pipeline: RenderPipeline,
    target: Texture,
    readback: Buffer,
    params: Buffer,
    sampler: Sampler,
}

pub(super) enum Artwork {
    Ink(GrayImage),
    Bound(BindGroup),
}

static RENDERER: LazyLock<Option<Mutex<Renderer>>> =
    LazyLock::new(|| smol::block_on(Renderer::new()).map(Mutex::new));

pub(super) async fn draw(art: Artwork, values: [f32; 8]) -> Option<(Artwork, RenderImage)> {
    smol::unblock(move || {
        let renderer = RENDERER.as_ref()?;
        let binding = match art {
            Artwork::Ink(mask) => {
                let field = contour(mask);
                renderer.lock().ok()?.bind(&field)
            }
            Artwork::Bound(group) => group,
        };
        let frame = renderer.lock().ok()?.frame(&binding, values)?;
        Some((Artwork::Bound(binding), frame))
    })
    .await
}

impl Renderer {
    async fn new() -> Option<Self> {
        let adapter = Instance::default()
            .request_adapter(&RequestAdapterOptions {
                power_preference: PowerPreference::LowPower,
                ..Default::default()
            })
            .await
            .ok()?;
        if adapter.get_info().device_type == DeviceType::Cpu {
            return None;
        }
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                required_limits: Limits::downlevel_defaults(),
                ..Default::default()
            })
            .await
            .ok()?;
        let scope = device.push_error_scope(ErrorFilter::Validation);
        let module = device.create_shader_module(include_wgsl!("cards.wgsl"));
        let format = TextureFormat::Bgra8Unorm;
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Cloak value cards"),
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        if let Some(error) = scope.pop().await {
            eprintln!("Cloak value card shader: {error}");
            return None;
        }
        let target = texture(
            &device,
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 32,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&BufferDescriptor {
            label: None,
            size: (ROW * SIDE).into(),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            device,
            queue,
            pipeline,
            target,
            readback,
            params,
            sampler,
        })
    }

    fn bind(&self, field: &[u8]) -> BindGroup {
        let mark = texture(
            &self.device,
            TextureFormat::R8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        );
        self.queue.write_texture(
            mark.as_image_copy(),
            field,
            TexelCopyBufferLayout {
                bytes_per_row: Some(SIDE),
                ..Default::default()
            },
            SIZE,
        );
        self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&mark.create_view(&Default::default())),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn frame(&self, group: &BindGroup, values: [f32; 8]) -> Option<RenderImage> {
        self.queue
            .write_buffer(&self.params, 0, values.map(f32::to_le_bytes).as_flattened());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.target.create_view(&Default::default()),
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: TexelCopyBufferLayout {
                    bytes_per_row: Some(ROW),
                    ..Default::default()
                },
            },
            SIZE,
        );
        self.queue.submit([encoder.finish()]);
        self.readback.map_async(MapMode::Read, .., |_| {});
        self.device.poll(PollType::wait_indefinitely()).ok()?;
        let bytes = self.readback.get_mapped_range(..).ok()?.to_vec();
        self.readback.unmap();
        let frame = Frame::new(RgbaImage::from_raw(SIDE, SIDE, bytes)?);
        Some(RenderImage::new(vec![frame]))
    }
}

fn texture(device: &Device, format: TextureFormat, usage: TextureUsages) -> Texture {
    device.create_texture(&TextureDescriptor {
        size: SIZE,
        label: None,
        dimension: TextureDimension::D2,
        texture_binding_view_dimension: None,
        mip_level_count: 1,
        sample_count: 1,
        format,
        usage,
        view_formats: &[],
    })
}

// Signed chamfer distance to the actual brand silhouette. Two passes, once
// on entry. The field stores 4 units per pixel in the shader's 600px space.
fn contour(mask: GrayImage) -> Vec<u8> {
    let scale = (376. / mask.width() as f32).min(314. / mask.height() as f32);
    let w = (mask.width() as f32 * scale).round() as u32;
    let h = (mask.height() as f32 * scale).round() as u32;
    let filter = if mask.width() < 50 {
        imageops::FilterType::Nearest
    } else {
        imageops::FilterType::Triangle
    };
    let ink = imageops::resize(&mask, w, h, filter);
    let mut square = GrayImage::new(SIDE, SIDE);
    imageops::replace(
        &mut square,
        &ink,
        ((SIDE - w) / 2).into(),
        ((SIDE - h) / 2).into(),
    );
    let stride = SIDE as usize;
    let pixels = square.as_raw();
    let mut field = vec![32.0_f32; pixels.len()];
    for i in stride..pixels.len() - stride {
        let inside = pixels[i] >= 128;
        if [i - 1, i + 1, i - stride, i + stride]
            .iter()
            .any(|&j| (pixels[j] >= 128) != inside)
        {
            field[i] = (pixels[i] as f32 / 255. - 0.5).abs();
        }
    }
    for _ in 0..2 {
        for i in stride + 1..field.len() - stride - 1 {
            let straight = field[i - 1].min(field[i - stride]) + 1.;
            let diagonal =
                field[i - stride - 1].min(field[i - stride + 1]) + std::f32::consts::SQRT_2;
            field[i] = field[i].min(straight).min(diagonal);
        }
        field.reverse();
    }
    field
        .into_iter()
        .zip(pixels)
        .map(|(d, &value)| {
            let signed = if value >= 128 { -d } else { d };
            (128. + signed * (2400. / SIDE as f32)).round() as u8
        })
        .collect()
}
