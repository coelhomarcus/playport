use std::{
    ptr::{self, NonNull},
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CFRetained;
use objc2_core_video::*;
use objc2_metal::{MTLPixelFormat, MTLTexture, MTLTextureType};
use wgpu::{
    Device, Extent3d, Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureUses, hal,
};

use crate::metrics::Metrics;

pub struct CapturedNv12 {
    buffer: CFRetained<CVPixelBuffer>,
    _retention: Retention,
}

// An owned Core Video image delivered by the producer can be handed to another
// queue. The retain prevents recycling. Access here is read-only and the image
// is moved between threads; no pixel locks, writes, or borrowed pointers escape.
unsafe impl Send for CapturedNv12 {}

impl CapturedNv12 {
    pub fn new(
        buffer: CFRetained<CVPixelBuffer>,
        metrics: Arc<Metrics>,
        arrival: Instant,
    ) -> Result<Self> {
        ensure!(
            CVPixelBufferGetIOSurface(Some(&buffer)).is_some(),
            "NV12 capture buffer has no IOSurface; use --video-path upload"
        );
        let count = metrics.iosurface_retained.fetch_add(1, Relaxed) + 1;
        metrics.iosurface_peak_retained.fetch_max(count, Relaxed);
        Ok(Self {
            buffer,
            _retention: Retention { metrics, arrival },
        })
    }
}

struct Retention {
    metrics: Arc<Metrics>,
    arrival: Instant,
}

impl Drop for Retention {
    fn drop(&mut self) {
        self.metrics
            .iosurface_retention
            .record(self.arrival.elapsed());
        self.metrics.iosurface_retained.fetch_sub(1, Relaxed);
    }
}

pub struct PlaneReferences {
    _planes: [CFRetained<CVMetalTexture>; 2],
    _image: CapturedNv12,
}

// After import these references serve only to defer release. Core Video
// supports releasing them in a Metal completion handler on a different thread.
unsafe impl Send for PlaneReferences {}

pub type RetainedPlanes = Arc<Mutex<PlaneReferences>>;

pub struct ImportedPlanes {
    pub textures: [Texture; 2],
    pub references: RetainedPlanes,
}

pub struct MetalImporter {
    device: Device,
    cache: CFRetained<CVMetalTextureCache>,
}

impl MetalImporter {
    pub fn new(device: &Device) -> Result<Self> {
        let mut cache = ptr::null_mut();
        let status = unsafe {
            let raw_device = device
                .as_hal::<hal::api::Metal>()
                .context("no Metal wgpu device")?;
            CVMetalTextureCache::create(
                None,
                None,
                raw_device.raw_device(),
                None,
                NonNull::from(&mut cache),
            )
        };
        ensure!(status == 0, "CVMetalTextureCacheCreate failed ({status})");
        let cache = unsafe {
            CFRetained::from_raw(NonNull::new(cache).context("missing Metal texture cache")?)
        };
        Ok(Self {
            device: device.clone(),
            cache,
        })
    }

    pub fn import(&self, image: CapturedNv12) -> Result<ImportedPlanes> {
        let (y, y_reference) = import_plane(
            &self.device,
            &self.cache,
            &image.buffer,
            0,
            TextureFormat::R8Unorm,
            MTLPixelFormat::R8Unorm,
        )?;
        let (uv, uv_reference) = import_plane(
            &self.device,
            &self.cache,
            &image.buffer,
            1,
            TextureFormat::Rg8Unorm,
            MTLPixelFormat::RG8Unorm,
        )?;
        Ok(ImportedPlanes {
            textures: [y, uv],
            references: Arc::new(Mutex::new(PlaneReferences {
                _planes: [y_reference, uv_reference],
                _image: image,
            })),
        })
    }
}

fn import_plane(
    device: &Device,
    cache: &CVMetalTextureCache,
    sample: &CVPixelBuffer,
    plane: usize,
    format: TextureFormat,
    metal_format: MTLPixelFormat,
) -> Result<(Texture, CFRetained<CVMetalTexture>)> {
    let width = CVPixelBufferGetWidthOfPlane(sample, plane);
    let height = CVPixelBufferGetHeightOfPlane(sample, plane);
    let extent = Extent3d {
        width: u32::try_from(width)?,
        height: u32::try_from(height)?,
        depth_or_array_layers: 1,
    };
    let mut surface = ptr::null_mut();
    // The cache was created on the same MTLDevice as wgpu. Each texture is
    // populated by the producer before delivery and imported only for shader reads.
    unsafe {
        let status = CVMetalTextureCache::create_texture_from_image(
            None,
            cache,
            sample,
            None,
            metal_format,
            width,
            height,
            plane,
            NonNull::from(&mut surface),
        );
        ensure!(
            status == 0,
            "CVMetalTextureCacheCreateTextureFromImage failed ({status})"
        );
        let surface =
            CFRetained::from_raw(NonNull::new(surface).context("missing CVMetalTexture")?);
        let raw = CVMetalTextureGetTexture(&surface).context("missing MTLTexture")?;
        ensure!(
            raw.width() == width
                && raw.height() == height
                && raw.pixelFormat() == metal_format
                && raw.textureType() == MTLTextureType::Type2D
                && raw.mipmapLevelCount() == 1
                && raw.arrayLength() == 1
                && raw.sampleCount() == 1,
            "unexpected texture backing the Core Video plane"
        );
        let hal_texture = hal::metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            extent.into(),
            None,
        );
        let texture = device.create_texture_from_hal::<hal::api::Metal>(
            hal_texture,
            &TextureDescriptor {
                label: Some("imported Core Video plane"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            TextureUses::RESOURCE,
        );
        Ok((texture, surface))
    }
}
