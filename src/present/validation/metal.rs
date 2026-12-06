use std::ptr::{self, NonNull};

use crate::metal_video::{CapturedNv12, MetalImporter};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_video::*;

use super::*;

#[test]
#[ignore = "requires Core Video and a physical Metal adapter"]
fn imports_nv12_iosurface_into_wgpu() -> Result<()> {
    let mut options = InstanceDescriptor::new_without_display_handle();
    options.backends = Backends::METAL;
    let instance = Instance::new(options);
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;

    let format = TextureFormat::Rgba8Unorm;
    let pipeline = video_pipeline(&device, format);
    let buffer = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 2,
        packing: Packing::Nv12,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Limited,
            matrix: Matrix::Bt709,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    queue.write_buffer(
        &buffer,
        0,
        bytemuck::bytes_of(&uniforms(
            &mode,
            &mode.color,
            4,
            2,
            Scaling::Native,
            &Picture::default(),
            false,
        )),
    );

    // Create one IOSurface-backed Core Video sample with the same YUV codes as
    // the upload test. Release the source and both wrappers on GPU completion.
    unsafe {
        let surface_options = CFDictionary::<CFString, CFType>::empty();
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            ],
            &[&*surface_options, CFBoolean::new(true)],
        );
        let mut sample = ptr::null_mut();
        let status = CVPixelBufferCreate(
            None,
            4,
            2,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            Some(attributes.as_opaque()),
            NonNull::from(&mut sample),
        );
        ensure!(status == 0, "CVPixelBufferCreate failed ({status})");
        let sample =
            CFRetained::from_raw(NonNull::new(sample).context("missing Core Video buffer")?);
        fill_pattern(&sample)?;

        let metrics = Arc::new(Metrics::default());
        let image = CapturedNv12::new(sample, metrics.clone(), Instant::now())?;
        let imported = MetalImporter::new(&device)?.import(image)?;
        let views = imported
            .textures
            .each_ref()
            .map(|texture| texture.create_view(&Default::default()));
        let bind = video_bind_group(&device, &pipeline, &buffer, &views);
        assert_eq!(metrics.iosurface_retained.load(Relaxed), 1);
        validate_pixels(
            &device,
            &queue,
            &pipeline,
            &bind,
            format,
            imported.references,
        )?;
        assert_eq!(metrics.iosurface_retained.load(Relaxed), 0);
        Ok(())
    }
}

fn fill_pattern(sample: &CVPixelBuffer) -> Result<()> {
    // The sample was allocated by this test and is exclusively owned here.
    unsafe {
        ensure!(
            CVPixelBufferGetPlaneCount(sample) == 2,
            "invalid Core Video plane count"
        );
        let flags = CVPixelBufferLockFlags::empty();
        let status = CVPixelBufferLockBaseAddress(sample, flags);
        ensure!(
            status == 0,
            "CVPixelBufferLockBaseAddress failed ({status})"
        );
        let result = (|| {
            let y_rows = [[16, 235, 63, 63], [235, 16, 63, 63]];
            let uv_rows = [[128, 128, 102, 240]];
            for (plane, rows) in [y_rows.as_slice(), uv_rows.as_slice()]
                .into_iter()
                .enumerate()
            {
                let base = CVPixelBufferGetBaseAddressOfPlane(sample, plane).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(sample, plane);
                ensure!(
                    !base.is_null()
                        && stride >= 4
                        && CVPixelBufferGetHeightOfPlane(sample, plane) == rows.len(),
                    "invalid Core Video plane bounds"
                );
                for (y, row) in rows.iter().enumerate() {
                    ptr::copy_nonoverlapping(row.as_ptr(), base.add(y * stride), row.len());
                }
            }
            Ok(())
        })();
        let status = CVPixelBufferUnlockBaseAddress(sample, flags);
        ensure!(
            status == 0,
            "CVPixelBufferUnlockBaseAddress failed ({status})"
        );
        result
    }
}
