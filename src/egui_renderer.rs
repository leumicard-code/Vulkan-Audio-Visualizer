// ============================================================================
// egui_renderer.rs — Self-Contained egui 0.31 Backend Directly on wgpu 30.0
// ============================================================================

use std::collections::HashMap;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EguiUniforms {
    screen_size_points: [f32; 2],
    output_is_srgb: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EguiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

const EGUI_WGSL: &str = r#"
struct Uniforms {
    screen_size_points: vec2<f32>,
    output_is_srgb: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var t_tex: texture_2d<f32>;
@group(1) @binding(1) var s_tex: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

fn linear_from_srgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let x = 2.0 * in.pos.x / u.screen_size_points.x - 1.0;
    let y = 1.0 - 2.0 * in.pos.y / u.screen_size_points.y;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = in.uv;
    if (u.output_is_srgb != 0u) {
        out.color = vec4<f32>(linear_from_srgb(in.color.rgb), in.color.a);
    } else {
        out.color = in.color;
    }
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let tex_col = textureSample(t_tex, s_tex, in.uv);
    return in.color * tex_col;
}
"#;

struct EguiTextureEntry {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

struct DrawCall {
    texture_id: egui::TextureId,
    scissor: [u32; 4],
    index_start: u32,
    index_end: u32,
    base_vertex: i32,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct SamplerKey {
    mag_linear: bool,
    min_linear: bool,
    wrap: u8, // 0=clamp, 1=repeat, 2=mirror
}

impl SamplerKey {
    fn from_options(opts: &egui::TextureOptions) -> Self {
        let wrap = match opts.wrap_mode {
            egui::TextureWrapMode::ClampToEdge => 0,
            egui::TextureWrapMode::Repeat => 1,
            egui::TextureWrapMode::MirroredRepeat => 2,
        };
        Self {
            mag_linear: matches!(opts.magnification, egui::TextureFilter::Linear),
            min_linear: matches!(opts.minification, egui::TextureFilter::Linear),
            wrap,
        }
    }
}

pub struct EguiWgpuRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    tex_format: wgpu::TextureFormat,
    output_is_srgb: bool,
    samplers: HashMap<SamplerKey, wgpu::Sampler>,
    textures: HashMap<egui::TextureId, EguiTextureEntry>,
    vbuf: wgpu::Buffer,
    vbuf_cap: usize,
    ibuf: wgpu::Buffer,
    ibuf_cap: usize,
    staged_verts: Vec<EguiVertex>,
    staged_indices: Vec<u32>,
    draw_calls: Vec<DrawCall>,
}

impl EguiWgpuRenderer {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let output_is_srgb = target_format.is_srgb();
        let tex_format = if output_is_srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("egui WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(EGUI_WGSL.into()),
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("egui Uniform BGL"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("egui Texture BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("egui PipelineLayout"),
            bind_group_layouts: &[Some(&uniform_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });

        let vertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 16,
                shader_location: 2,
            },
        ];

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<EguiVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertex_attrs,
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("egui RenderPipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("egui Uniforms"),
            contents: bytemuck::bytes_of(&EguiUniforms {
                screen_size_points: [1280.0, 800.0],
                output_is_srgb: u32::from(output_is_srgb),
                _pad: 0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("egui Uniform BG"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let init_vcap = 4096;
        let init_icap = 8192;
        let vbuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("egui Vertex Buffer"),
            size: (init_vcap * std::mem::size_of::<EguiVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ibuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("egui Index Buffer"),
            size: (init_icap * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            uniform_buf,
            uniform_bg,
            tex_bgl,
            tex_format,
            output_is_srgb,
            samplers: HashMap::new(),
            textures: HashMap::new(),
            vbuf,
            vbuf_cap: init_vcap,
            ibuf,
            ibuf_cap: init_icap,
            staged_verts: Vec::with_capacity(init_vcap),
            staged_indices: Vec::with_capacity(init_icap),
            draw_calls: Vec::with_capacity(64),
        }
    }

    fn sampler_for(&mut self, device: &wgpu::Device, opts: &egui::TextureOptions) -> &wgpu::Sampler {
        let key = SamplerKey::from_options(opts);
        self.samplers.entry(key).or_insert_with(|| {
            let addr = match key.wrap {
                1 => wgpu::AddressMode::Repeat,
                2 => wgpu::AddressMode::MirrorRepeat,
                _ => wgpu::AddressMode::ClampToEdge,
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("egui Sampler"),
                address_mode_u: addr,
                address_mode_v: addr,
                address_mode_w: addr,
                mag_filter: if key.mag_linear {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                },
                min_filter: if key.min_linear {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                },
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            })
        })
    }

    pub fn update_textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        deltas: &[(egui::TextureId, egui::epaint::ImageDelta)],
    ) {
        for (id, delta) in deltas {
            let (width, height, rgba): (u32, u32, Vec<u8>) = match &delta.image {
                egui::ImageData::Color(img) => {
                    let mut bytes = Vec::with_capacity(img.pixels.len() * 4);
                    for px in &img.pixels {
                        bytes.extend_from_slice(&px.to_array());
                    }
                    (img.size[0] as u32, img.size[1] as u32, bytes)
                }
                egui::ImageData::Font(font_img) => {
                    let mut bytes = Vec::with_capacity(font_img.pixels.len() * 4);
                    for px in font_img.srgba_pixels(None) {
                        bytes.extend_from_slice(&px.to_array());
                    }
                    (font_img.size[0] as u32, font_img.size[1] as u32, bytes)
                }
            };

            if width == 0 || height == 0 {
                continue;
            }

            if let Some([ox, oy]) = delta.pos {
                // Partial texture sub-rectangle update
                if let Some(existing) = self.textures.get(id) {
                    let ox = ox as u32;
                    let oy = oy as u32;
                    if ox + width <= existing.width && oy + height <= existing.height {
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &existing.texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d { x: ox, y: oy, z: 0 },
                                aspect: wgpu::TextureAspect::All,
                            },
                            &rgba,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(4 * width),
                                rows_per_image: Some(height),
                            },
                            wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                }
            } else {
                // Full texture allocation & upload
                let size = wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                };
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("egui Texture"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.tex_format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * width),
                        rows_per_image: Some(height),
                    },
                    size,
                );
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let _ = self.sampler_for(device, &delta.options);
                let key = SamplerKey::from_options(&delta.options);
                let sampler = &self.samplers[&key];
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("egui Texture BG"),
                    layout: &self.tex_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                });
                self.textures.insert(
                    *id,
                    EguiTextureEntry {
                        texture,
                        bind_group,
                        width,
                        height,
                    },
                );
            }
        }
    }

    pub fn free_textures(&mut self, ids: &[egui::TextureId]) {
        for id in ids {
            self.textures.remove(id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        screen_px_w: u32,
        screen_px_h: u32,
        pixels_per_point: f32,
        primitives: &[egui::ClippedPrimitive],
    ) {
        if screen_px_w == 0 || screen_px_h == 0 || primitives.is_empty() {
            return;
        }
        let ppp = pixels_per_point.max(0.25);

        self.staged_verts.clear();
        self.staged_indices.clear();
        self.draw_calls.clear();

        for cp in primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &cp.primitive else {
                continue;
            };
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            if !self.textures.contains_key(&mesh.texture_id) {
                continue;
            }

            let min_x = (cp.clip_rect.min.x * ppp).round().clamp(0.0, screen_px_w as f32) as u32;
            let min_y = (cp.clip_rect.min.y * ppp).round().clamp(0.0, screen_px_h as f32) as u32;
            let max_x = (cp.clip_rect.max.x * ppp).round().clamp(0.0, screen_px_w as f32) as u32;
            let max_y = (cp.clip_rect.max.y * ppp).round().clamp(0.0, screen_px_h as f32) as u32;
            if min_x >= max_x || min_y >= max_y {
                continue;
            }

            let base_vertex = self.staged_verts.len() as i32;
            let index_start = self.staged_indices.len() as u32;

            self.staged_verts.extend(mesh.vertices.iter().map(|v| EguiVertex {
                pos: [v.pos.x, v.pos.y],
                uv: [v.uv.x, v.uv.y],
                color: v.color.to_array(),
            }));
            self.staged_indices.extend_from_slice(&mesh.indices);

            let index_end = self.staged_indices.len() as u32;
            self.draw_calls.push(DrawCall {
                texture_id: mesh.texture_id,
                scissor: [min_x, min_y, max_x - min_x, max_y - min_y],
                index_start,
                index_end,
                base_vertex,
            });
        }

        if self.draw_calls.is_empty() {
            return;
        }

        if self.staged_verts.len() > self.vbuf_cap {
            self.vbuf_cap = self.staged_verts.len().next_power_of_two();
            self.vbuf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("egui Vertex Buffer"),
                size: (self.vbuf_cap * std::mem::size_of::<EguiVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if self.staged_indices.len() > self.ibuf_cap {
            self.ibuf_cap = self.staged_indices.len().next_power_of_two();
            self.ibuf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("egui Index Buffer"),
                size: (self.ibuf_cap * std::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }

        let uniforms = EguiUniforms {
            screen_size_points: [screen_px_w as f32 / ppp, screen_px_h as f32 / ppp],
            output_is_srgb: u32::from(self.output_is_srgb),
            _pad: 0,
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
        queue.write_buffer(&self.vbuf, 0, bytemuck::cast_slice(&self.staged_verts));
        queue.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(&self.staged_indices));

        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("egui HUD Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        rpass.set_pipeline(&self.pipeline);
        rpass.set_bind_group(0, &self.uniform_bg, &[]);
        rpass.set_vertex_buffer(0, self.vbuf.slice(..));
        rpass.set_index_buffer(self.ibuf.slice(..), wgpu::IndexFormat::Uint32);

        for call in &self.draw_calls {
            let Some(tex_entry) = self.textures.get(&call.texture_id) else {
                continue;
            };
            rpass.set_bind_group(1, &tex_entry.bind_group, &[]);
            rpass.set_scissor_rect(
                call.scissor[0],
                call.scissor[1],
                call.scissor[2],
                call.scissor[3],
            );
            rpass.draw_indexed(call.index_start..call.index_end, call.base_vertex, 0..1);
        }
    }
}
