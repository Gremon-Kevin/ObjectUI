//! Vulkan instance, physical device, logical device, graphics queue, and the
//! shared allocators (memory + command buffer) used by the renderer.

use std::sync::Arc;
use anyhow::{anyhow, Context, Result};
use vulkano::{
    command_buffer::allocator::{StandardCommandBufferAllocator, StandardCommandBufferAllocatorCreateInfo},
    device::{
        physical::PhysicalDeviceType,
        Device, DeviceCreateInfo, DeviceExtensions, Features, QueueCreateInfo, QueueFlags,
    },
    instance::{Instance, InstanceCreateInfo, InstanceExtensions},
    library::VulkanLibrary,
    memory::allocator::StandardMemoryAllocator,
    swapchain::Surface,
    Version,
};
use vulkano::descriptor_set::allocator::{
    StandardDescriptorSetAllocator, StandardDescriptorSetAllocatorCreateInfo,
};

use crate::atlas::VulkanAtlas;

/// Bundle of Vulkan objects shared across all windows/renderers created from
/// the same logical device. Cheap to wrap in `Rc` and clone.
pub struct VulkanDevice {
    pub(crate) instance: Arc<Instance>,
    pub(crate) physical_device: Arc<vulkano::device::physical::PhysicalDevice>,
    pub(crate) device: Arc<Device>,
    pub(crate) queue: Arc<vulkano::device::Queue>,
    pub(crate) queue_family_index: u32,
    pub(crate) memory_allocator: Arc<StandardMemoryAllocator>,
    pub(crate) command_buffer_allocator: Arc<StandardCommandBufferAllocator>,
    pub(crate) descriptor_set_allocator: StandardDescriptorSetAllocator,
    /// 持久 glyph atlas，跨 renderer 重建共享 cache。gpui 在 resize/状态变时
    /// 可能重建 platform window → 新 VulkanRenderer；若 atlas 挂 renderer 上，
    /// 每次 cache 清空 → 全 glyph miss → 全重传 1MB（9ms/帧 = DWM 拉伸根因）。
    /// 挂 device 上则 cache 存活，仅首帧冷启动 miss。
    pub(crate) atlas: Arc<VulkanAtlas>,
}

impl VulkanDevice {
    /// 跨 crate 唯一需 accessor 的字段：平台窗口 surface 创建需 `Arc<Instance>`。
    pub fn instance(&self) -> &Arc<Instance> {
        &self.instance
    }

    /// Create the Vulkan instance, pick the best physical device, create the
    /// logical device with a single graphics queue, and stand up allocators.
    pub fn new() -> Result<Self> {
        let library = VulkanLibrary::new().context("vulkan loader (vulkan-1.dll) not found")?;

        // Enable validation layers + debug utils if the loader exposes them
        // (i.e. the Vulkan SDK is installed). This is essential for catching
        // invalid Vulkan usage that would otherwise segfault the driver.
        let mut available_layers = library
            .layer_properties()
            .context("enumerate layer properties")?;
        let validation_available = available_layers
            .any(|l| l.name() == "VK_LAYER_KHRONOS_validation");
        let mut instance_extensions = InstanceExtensions::empty();
        instance_extensions.khr_surface = true;
        instance_extensions.khr_get_physical_device_properties2 = true;
        #[cfg(target_os = "windows")]
        {
            instance_extensions.khr_win32_surface = true;
        }
        #[cfg(target_os = "linux")]
        {
            instance_extensions.khr_wayland_surface = true;
        }
        if validation_available {
            instance_extensions.ext_debug_utils = true;
        }
        let enabled_layers: Vec<String> = if validation_available {
            vec!["VK_LAYER_KHRONOS_validation".to_string()]
        } else {
            vec![]
        };
        log::info!(
            "vulkan validation_layers={} debug_utils={}",
            validation_available, validation_available
        );

        let instance = Instance::new(
            Arc::clone(&library),
            InstanceCreateInfo {
                application_name: Some("objectui".into()),
                enabled_extensions: instance_extensions,
                enabled_layers,
                max_api_version: Some(Version::V1_1),
                ..Default::default()
            },
        )
        .context("failed to create Vulkan instance")?;

        // Pick the "best" physical device: prefer discrete gpu, then integrated,
        // then whatever's first. Must support a graphics queue family.
        let physical_device = instance
            .enumerate_physical_devices()
            .context("enumerate physical devices")?
            .filter(|pd| {
                pd.queue_family_properties()
                    .iter()
                    .any(|qf| qf.queue_flags.contains(QueueFlags::GRAPHICS))
            })
            .min_by_key(|pd| match pd.properties().device_type {
                PhysicalDeviceType::DiscreteGpu => 0,
                PhysicalDeviceType::IntegratedGpu => 1,
                PhysicalDeviceType::VirtualGpu => 2,
                PhysicalDeviceType::Cpu => 3,
                _ => 4,
            })
            .ok_or_else(|| anyhow!("no physical device with a graphics queue"))?;

        let queue_family_index = physical_device
            .queue_family_properties()
            .iter()
            .enumerate()
            .find(|(_, qf)| qf.queue_flags.contains(QueueFlags::GRAPHICS))
            .map(|(i, _)| i as u32)
            .expect("graphics queue family (filtered above)");

        let device_extensions = DeviceExtensions {
            khr_swapchain: true,
            ..DeviceExtensions::empty()
        };

        let (device, mut queues) = Device::new(
            Arc::clone(&physical_device),
            DeviceCreateInfo {
                enabled_extensions: device_extensions,
                enabled_features: Features::default(),
                queue_create_infos: vec![QueueCreateInfo {
                    queue_family_index,
                    queues: vec![1.0],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .context("failed to create logical device")?;

        let queue = queues
            .next()
            .ok_or_else(|| anyhow!("device returned no queue"))?;

        let memory_allocator = Arc::new(StandardMemoryAllocator::new_default(Arc::clone(&device)));
        let command_buffer_allocator = Arc::new(StandardCommandBufferAllocator::new(
            Arc::clone(&device),
            StandardCommandBufferAllocatorCreateInfo::default(),
        ));
        let descriptor_set_allocator = StandardDescriptorSetAllocator::new(
            Arc::clone(&device),
            StandardDescriptorSetAllocatorCreateInfo::default(),
        );

        let atlas = Arc::new(VulkanAtlas::new(
            Arc::clone(&memory_allocator),
            Arc::clone(&command_buffer_allocator),
            Arc::clone(&queue),
            queue_family_index,
        ));

        Ok(Self {
            instance,
            physical_device,
            device,
            queue,
            queue_family_index,
            memory_allocator,
            command_buffer_allocator,
            descriptor_set_allocator,
            atlas,
        })
    }

    /// Convenience: whether this instance can present to the given surface
    /// on the graphics queue.
    pub fn graphics_queue_supports_surface(&self, surface: &Surface) -> Result<bool> {
        Ok(self
            .physical_device
            .surface_support(self.queue_family_index, surface)
            .context("surface_support query")?)
    }
}
