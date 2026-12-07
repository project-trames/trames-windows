// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
pub(super) fn image(
    c: &Context,
    f: &mut Frame,
    g: &super::super::scene::Gpu,
) -> io::Result<vk::Image> {
    if g.width == 0
        || g.height == 0
        || g.width > 8192
        || g.height > 8192
        || g.format != 44
        || g.size == 0
        || g.size > 1024 * 1024 * 1024
    {
        return Err(error("invalid GPU allocation geometry"));
    }
    if let Some(image) = f.imports.get(&g.handle) {
        return Ok(*image);
    }
    let d = &c.device;
    let usage = vk::ImageUsageFlags::from_raw(g.usage);
    if !usage.contains(vk::ImageUsageFlags::SAMPLED) {
        return Err(error("GPU allocation cannot be sampled"));
    }
    let mut external = vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32);
    let image = unsafe {
        d.create_image(
            &vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::B8G8R8A8_UNORM)
                .extent(vk::Extent3D {
                    width: g.width,
                    height: g.height,
                    depth: 1,
                })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED)
                .push_next(&mut external),
            None,
        )
    }
    .map_err(error)?;
    f.images.push(image);
    let req = unsafe { d.get_image_memory_requirements(image) };
    if g.memory_type >= 32 || req.memory_type_bits & (1 << g.memory_type) == 0 || req.size > g.size
    {
        return Err(error(
            "GPU allocation does not match original memory requirements",
        ));
    }
    let mut import = vk::ImportMemoryWin32HandleInfoKHR::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32)
        .handle(g.handle as isize);
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let memory = unsafe {
        d.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(g.size)
                .memory_type_index(g.memory_type)
                .push_next(&mut import)
                .push_next(&mut dedicated),
            None,
        )
    }
    .map_err(error)?;
    f.memory.push(memory);
    unsafe { d.bind_image_memory(image, memory, 0) }.map_err(error)?;
    f.imports.insert(g.handle, image);
    Ok(image)
}
