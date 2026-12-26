//! Offscreen images: draw into a fresh target, read it back, encode a PNG.

use super::{Camera, DrawStats, Frame, Renderer, Scene, WAIT};
use crate::World;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use std::sync::mpsc;
use wgpu as gpu;

#[derive(Debug, Serialize)]
pub struct Capture {
    pub camera: Camera,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutaway: Option<String>,
    pub backend: String,
    pub stats: DrawStats,
    pub png_base64: String,
}

impl Renderer {
    pub fn capture(
        &mut self,
        world: &World,
        camera: Camera,
        cutaway: Option<String>,
        frame: &Frame,
    ) -> Result<Capture, String> {
        let geometry = self.upload(world, None)?;
        self.capture_scene(&geometry, camera, cutaway, frame)
    }

    pub(crate) fn capture_scene(
        &mut self,
        geometry: &impl Scene,
        camera: Camera,
        cutaway: Option<String>,
        frame: &Frame,
    ) -> Result<Capture, String> {
        let target = self.target(camera.size);
        // A capture reports what it takes to draw it, whatever came before.
        self.lamplight.forget();
        self.flues.forget();
        self.sky_key.clear();
        self.rain_key.clear();
        self.shadow_key.clear();
        self.sky_movers_key.clear();
        let stats = self.draw(geometry, camera, &target, cutaway.as_deref(), frame);
        Ok(Capture {
            camera,
            cutaway,
            backend: self.backend.clone(),
            stats,
            png_base64: self.png_base64(&target.output)?,
        })
    }

    pub(crate) fn png_base64(&self, output: &gpu::Texture) -> Result<String, String> {
        let rgba = self.readback(output)?;
        Ok(STANDARD.encode(Self::encode_png([output.width(), output.height()], &rgba)?))
    }

    pub(crate) fn readback(&self, output: &gpu::Texture) -> Result<Vec<u8>, String> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let width_bytes = output.width() * 4;
        let stride = width_bytes.next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&gpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(stride) * u64::from(output.height()),
            usage: gpu::BufferUsages::COPY_DST | gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            output.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            output.size(),
        );
        let index = self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(gpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        self.device
            .poll(gpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(WAIT),
            })
            .map_err(|e| format!("capture poll failed: {e}"))?;
        rx.recv_timeout(WAIT)
            .map_err(|e| format!("capture callback failed: {e}"))?
            .map_err(|e| format!("capture mapping failed: {e}"))?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let mut rgba = Vec::with_capacity((width_bytes * output.height()) as usize);
        for row in mapped.chunks_exact(stride as usize) {
            rgba.extend_from_slice(&row[..width_bytes as usize]);
        }
        Ok(rgba)
    }

    pub(super) fn encode_png([width, height]: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>, String> {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(rgba).map_err(|e| e.to_string())?;
            writer.finish().map_err(|e| e.to_string())?;
        }
        Ok(png)
    }
}
