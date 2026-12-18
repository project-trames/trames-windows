// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in validation readback; absent from normal presentation work.
use super::*;
pub(super) struct Capture {
    memory: vk::DeviceMemory,
    width: u32,
    height: u32,
}
pub(super) fn record(
    c: &Context,
    f: &mut Frame,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    extent: vk::Extent2D,
    probe: bool,
) -> io::Result<Option<Capture>> {
    let full = std::env::var_os("TRAMES_GPU_CAPTURE_DIR").is_some();
    if !probe && !full {
        return Ok(None);
    }
    // Reuse the existing submission and fence. Never copy a whole image
    // for the marker probe or write it to the frame log.
    let (offset, extent) = if full {
        (vk::Offset3D::default(), extent)
    } else {
        (
            vk::Offset3D {
                x: (extent.width / 2) as i32,
                y: (extent.height / 2) as i32,
                z: 0,
            },
            vk::Extent2D {
                width: 1,
                height: 1,
            },
        )
    };
    let d = &c.device;
    let length = u64::from(extent.width) * u64::from(extent.height) * 4;
    let buffer = unsafe {
        d.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(length)
                .usage(vk::BufferUsageFlags::TRANSFER_DST),
            None,
        )
    }
    .map_err(error)?;
    f.buffers.push(buffer);
    let req = unsafe { d.get_buffer_memory_requirements(buffer) };
    let memory = unsafe {
        d.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(c.memory(
                    req.memory_type_bits,
                    vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
                )?),
            None,
        )
    }
    .map_err(error)?;
    f.memory.push(memory);
    unsafe { d.bind_buffer_memory(buffer, memory, 0) }.map_err(error)?;
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let barrier = vk::ImageMemoryBarrier::default()
        .image(image)
        .old_layout(vk::ImageLayout::PRESENT_SRC_KHR)
        .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
        .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .subresource_range(range);
    unsafe {
        d.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier],
        );
        d.cmd_copy_image_to_buffer(
            cmd,
            image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            buffer,
            &[vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_offset(offset)
                .image_extent(vk::Extent3D {
                    width: extent.width,
                    height: extent.height,
                    depth: 1,
                })],
        );
        d.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::HOST,
            vk::DependencyFlags::empty(),
            &[vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ)],
            &[],
            &[barrier
                .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                .src_access_mask(vk::AccessFlags::TRANSFER_READ)
                .dst_access_mask(vk::AccessFlags::empty())],
        );
    }
    Ok(Some(Capture {
        memory,
        width: extent.width,
        height: extent.height,
    }))
}
impl Capture {
    /// 1 for the blue control, 2 for the red response, 0 if unavailable.
    pub(super) fn marker(&self, c: &Context, format: vk::Format) -> u8 {
        // SAFETY: the transfer fence signaled and the coherent allocation
        // belongs to this frame. Read exactly the center texel.
        let pixel = unsafe {
            let Ok(address) =
                c.device
                    .map_memory(self.memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            else {
                return 0;
            };
            let index = (self.height as usize / 2) * self.width as usize + self.width as usize / 2;
            let pixel = address.cast::<[u8; 4]>().add(index).read();
            c.device.unmap_memory(self.memory);
            pixel
        };
        let [mut r, g, mut b, _] = pixel;
        if format == vk::Format::B8G8R8A8_UNORM {
            std::mem::swap(&mut r, &mut b);
        }
        match (r, g, b) {
            (0..=89, 0..=104, 181..) => 1,
            (181.., 0..=104, 0..=89) => 2,
            _ => 0,
        }
    }

    pub fn save(
        self,
        c: &Context,
        hwnd: isize,
        scene: &WindowSnapshot,
        frame: u64,
    ) -> io::Result<()> {
        let Some(path) = std::env::var_os("TRAMES_GPU_CAPTURE_DIR") else {
            return Ok(());
        };
        let path = std::path::PathBuf::from(path);
        std::fs::create_dir_all(&path)?;
        let name = format!("gpu-{hwnd:x}");
        let length = self.width as usize * self.height as usize * 4;
        let pointer = unsafe {
            c.device
                .map_memory(self.memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
        }
        .map_err(error)?;
        let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) };
        let result = std::fs::write(path.join(format!("{name}.bgra.tmp")), bytes);
        unsafe { c.device.unmap_memory(self.memory) };
        result?;
        std::fs::rename(
            path.join(format!("{name}.bgra.tmp")),
            path.join(format!("{name}.bgra")),
        )?;
        let properties = unsafe { c.instance.get_physical_device_properties(c.physical) };
        let device =
            unsafe { std::ffi::CStr::from_ptr(properties.device_name.as_ptr()) }.to_string_lossy();
        let metadata = serde_json::json!({"frame":frame,"width":self.width,"height":self.height,"device":device,"vendor":properties.vendor_id,"device_type":properties.device_type.as_raw(),"surfaces":scene.scene.len(),"gpu_planes":scene.scene.iter().filter(|p|p.buffer.gpu().is_some()).count()});
        std::fs::write(
            path.join(format!("{name}.json.tmp")),
            serde_json::to_vec_pretty(&metadata)?,
        )?;
        std::fs::rename(
            path.join(format!("{name}.json.tmp")),
            path.join(format!("{name}.json")),
        )
    }
}
