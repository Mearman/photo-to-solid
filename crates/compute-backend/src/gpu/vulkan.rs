//! The Vulkan backend, bound through `ash`. Its matrix products run on cooperative matrices where the device offers them for FP16 (`A-128`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::CStr;

use ash::vk;
use core_contracts::component::{BackendError, BackendRank, DeviceReport};

use super::native::{Machine, NativeBackend, note};
use super::translate;
use super::{Content, Pass, Program, Step};
use crate::kernel::Operator;
use crate::meter::{Held, Meter};

/// The identifier of this backend.
pub const VULKAN: &str = "vulkan";
/// The name of the matrix product on cooperative matrices, as the log gives it.
pub const MATRIX: &str = "multiply-cooperative";

/// The loader's library by its name on this platform.
#[must_use]
pub const fn driver_library() -> &'static str {
    if cfg!(windows) {
        "vulkan-1.dll"
    } else if cfg!(target_os = "android") {
        "libvulkan.so"
    } else {
        "libvulkan.so.1"
    }
}

/// The devices that will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceChoice {
    /// A GPU, or else a software device.
    Any,
    /// Only a GPU.
    Gpu,
    /// Only a software device.
    Software,
}

/// The uniform buffer's room for the parameters of one pass, the largest alignment that Vulkan lets a device ask for.
const PARAMETERS: u64 = 256;
/// The most workgroups along one axis that every device takes.
const GROUPS_MAX: u32 = 65_535;

fn error(result: vk::Result, bytes: u64) -> BackendError {
    match result {
        vk::Result::ERROR_DEVICE_LOST => BackendError::ContextLost,
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY => {
            BackendError::AllocationFailed(bytes)
        }
        other => BackendError::Opaque(other.to_string()),
    }
}

fn absent(call: &str) -> impl Fn(vk::Result) -> BackendError {
    let call = call.to_owned();
    move |result| BackendError::Unavailable(format!("{call} returned {result}"))
}

/// The sides of a cooperative matrix and the number of threads that share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cooperative {
    side: u32,
    lanes: u32,
}

/// An instance that ends when it is dropped.
struct Instance {
    handle: ash::Instance,
    entry: ash::Entry,
}

impl Drop for Instance {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: everything that was made from the instance is gone, since the machine drops it last.
        unsafe { self.handle.destroy_instance(None) };
    }
}

/// One Vulkan device.
pub struct VulkanMachine {
    device: ash::Device,
    queue: vk::Queue,
    family: u32,
    layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    pipelines: BTreeMap<Step, vk::Pipeline>,
    memory: vk::PhysicalDeviceMemoryProperties,
    report: DeviceReport,
    largest: u64,
    cooperative: Option<Cooperative>,
    /// Set by the harness, so that the next call finds the device lost.
    lost: Cell<bool>,
    // Declared last, so that it is dropped after the device.
    _instance: Instance,
}

/// What one dispatch makes, all of which goes when it is dropped.
struct Scope<'a> {
    device: &'a ash::Device,
    buffers: Vec<(vk::Buffer, vk::DeviceMemory, Option<Held>)>,
    descriptors: vk::DescriptorPool,
    commands: vk::CommandPool,
    fence: vk::Fence,
}

impl Drop for Scope<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the device has finished all work or is lost, and each object is destroyed once. Destroying a null handle does nothing.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.commands, None);
            self.device.destroy_descriptor_pool(self.descriptors, None);
            for (buffer, memory, _) in &self.buffers {
                self.device.destroy_buffer(*buffer, None);
                self.device.free_memory(*memory, None);
            }
        }
    }
}

impl Drop for VulkanMachine {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: no dispatch is running, and each object is destroyed once and before the device.
        unsafe {
            let _ = self.device.device_wait_idle();
            for pipeline in self.pipelines.values() {
                self.device.destroy_pipeline(*pipeline, None);
            }
            self.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            self.device.destroy_descriptor_set_layout(self.layout, None);
            self.device.destroy_device(None);
        }
    }
}

impl VulkanMachine {
    /// Opens a device through the loader's library `name`.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the loader's own result, and [`BackendError::Pipeline`] if a shader is refused.
    #[allow(unsafe_code)]
    pub fn open(name: &str, choice: DeviceChoice) -> Result<Self, BackendError> {
        // SAFETY: loading the driver runs its initialiser, as every Vulkan program does.
        let entry = unsafe { ash::Entry::load_from(name) };
        let entry = entry.map_err(|error| BackendError::Unavailable(format!("{name}: {error}")))?;
        let application = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let info = vk::InstanceCreateInfo::default().application_info(&application);
        // SAFETY: the structures live until the call returns, and so for every such call below.
        let handle = unsafe { entry.create_instance(&info, None) };
        let handle = handle.map_err(absent("vkCreateInstance"))?;
        let instance = Instance { handle, entry };
        // SAFETY: the instance is open.
        let all = unsafe { instance.handle.enumerate_physical_devices() };
        let all = all.map_err(absent("vkEnumeratePhysicalDevices"))?;
        let mut found = Vec::new();
        for physical in all {
            // SAFETY: the physical device comes from this instance.
            let properties = unsafe { instance.handle.get_physical_device_properties(physical) };
            let software = properties.device_type == vk::PhysicalDeviceType::CPU;
            let wanted = match choice {
                DeviceChoice::Any => true,
                DeviceChoice::Gpu => !software,
                DeviceChoice::Software => software,
            };
            if wanted && properties.api_version >= vk::API_VERSION_1_2 {
                let rank = match properties.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                    vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
                    _ => 3,
                };
                found.push((rank, physical, properties));
            }
        }
        found.sort_by_key(|(rank, ..)| *rank);
        let first = found.into_iter().next();
        let (_, physical, properties) = first.ok_or_else(|| {
            let reason = "vkEnumeratePhysicalDevices found no device of the wanted kind";
            BackendError::Unavailable(reason.to_owned())
        })?;
        Self::create(instance, physical, &properties)
    }

    #[allow(unsafe_code)]
    fn create(
        instance: Instance,
        physical: vk::PhysicalDevice,
        properties: &vk::PhysicalDeviceProperties,
    ) -> Result<Self, BackendError> {
        let handle = &instance.handle;
        // SAFETY: the physical device comes from this instance, and so for every call in this function.
        let families = unsafe { handle.get_physical_device_queue_family_properties(physical) };
        let mut families = (0u32..).zip(families);
        let family = families.find(|(_, own)| own.queue_flags.contains(vk::QueueFlags::COMPUTE));
        let (family, _) = family
            .ok_or_else(|| BackendError::Unavailable("no queue takes compute work".to_owned()))?;

        // SAFETY: as above.
        let extensions = unsafe { handle.enumerate_device_extension_properties(physical) };
        let extensions = extensions.map_err(absent("vkEnumerateDeviceExtensionProperties"))?;
        let cooperative = vk::KHR_COOPERATIVE_MATRIX_NAME;
        let offers = |wanted: &CStr| {
            let mut names = extensions.iter().map(|own| own.extension_name_as_c_str());
            names.any(|name| name == Ok(wanted))
        };
        let mut matrix = vk::PhysicalDeviceCooperativeMatrixFeaturesKHR::default();
        let mut twelve = vk::PhysicalDeviceVulkan12Features::default();
        let mut eleven = vk::PhysicalDeviceVulkan11Features::default();
        let mut all = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut eleven)
            .push_next(&mut twelve);
        if offers(cooperative) {
            all = all.push_next(&mut matrix);
        }
        // SAFETY: as above. The chain holds structures that this version or an offered extension defines.
        unsafe { handle.get_physical_device_features2(physical, &mut all) };
        if twelve.shader_float16 == 0 || eleven.storage_buffer16_bit_access == 0 {
            let reason = "the device does not compute with FP16 in storage buffers";
            return Err(BackendError::Unavailable(reason.to_owned()));
        }
        let shape = if matrix.cooperative_matrix != 0 && twelve.vulkan_memory_model != 0 {
            Self::shape(&instance, physical)
        } else {
            None
        };

        let mut matrix = vk::PhysicalDeviceCooperativeMatrixFeaturesKHR::default()
            .cooperative_matrix(shape.is_some());
        let mut twelve = vk::PhysicalDeviceVulkan12Features::default()
            .shader_float16(true)
            .vulkan_memory_model(shape.is_some())
            .vulkan_memory_model_device_scope(
                shape.is_some() && twelve.vulkan_memory_model_device_scope != 0,
            );
        let mut eleven =
            vk::PhysicalDeviceVulkan11Features::default().storage_buffer16_bit_access(true);
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let names = [cooperative.as_ptr()];
        let mut info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .push_next(&mut eleven)
            .push_next(&mut twelve);
        if shape.is_some() {
            info = info.enabled_extension_names(&names).push_next(&mut matrix);
        }
        // SAFETY: as above.
        let device = unsafe { handle.create_device(physical, &info, None) };
        let device = device.map_err(absent("vkCreateDevice"))?;

        let binding = |index, kind| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        };
        let bindings = [
            binding(0, vk::DescriptorType::UNIFORM_BUFFER),
            binding(1, vk::DescriptorType::STORAGE_BUFFER),
            binding(2, vk::DescriptorType::STORAGE_BUFFER),
            binding(3, vk::DescriptorType::STORAGE_BUFFER),
        ];
        let limits = properties.limits;
        let name = properties.device_name_as_c_str().unwrap_or(c"unknown");
        let version = properties.driver_version;
        let mut machine = Self {
            // SAFETY: the queue was asked for when the device was made.
            queue: unsafe { device.get_device_queue(family, 0) },
            device,
            family,
            layout: vk::DescriptorSetLayout::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            pipelines: BTreeMap::new(),
            // SAFETY: as above.
            memory: unsafe { handle.get_physical_device_memory_properties(physical) },
            report: DeviceReport {
                rank: BackendRank::NativeGpu,
                device: format!("{} through Vulkan", name.to_string_lossy()),
                version: Some(format!("{:#x} {version:#x}", properties.vendor_id)),
                software: properties.device_type == vk::PhysicalDeviceType::CPU,
            },
            largest: u64::from(limits.max_storage_buffer_range),
            cooperative: shape,
            lost: Cell::new(false),
            _instance: instance,
        };
        let refused = |result: vk::Result| BackendError::Pipeline(result.to_string());
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: the device is open, and this value destroys what is made.
        let layout = unsafe { machine.device.create_descriptor_set_layout(&info, None) };
        machine.layout = layout.map_err(refused)?;
        let layouts = [machine.layout];
        let info = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);
        // SAFETY: as above.
        let layout = unsafe { machine.device.create_pipeline_layout(&info, None) };
        machine.pipeline_layout = layout.map_err(refused)?;
        for step in Step::ALL {
            let words = match (*step, shape) {
                (Step::Multiply, Some(Cooperative { side, lanes })) => {
                    translate::cooperative(side, lanes)?
                }
                (step, _) => translate::spirv(step)?,
            };
            let pipeline = machine.pipeline(&words).map_err(refused)?;
            machine.pipelines.insert(*step, pipeline);
        }
        Ok(machine)
    }

    /// The largest square cooperative matrix of FP16 numbers that a subgroup shares.
    #[allow(unsafe_code)]
    fn shape(instance: &Instance, physical: vk::PhysicalDevice) -> Option<Cooperative> {
        let interface =
            ash::khr::cooperative_matrix::Instance::new(&instance.entry, &instance.handle);
        // SAFETY: the device offers the extension, and comes from this instance.
        let shapes =
            unsafe { interface.get_physical_device_cooperative_matrix_properties(physical) };
        let mut subgroup = vk::PhysicalDeviceSubgroupProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut subgroup);
        // SAFETY: as above.
        unsafe {
            let handle = &instance.handle;
            handle.get_physical_device_properties2(physical, &mut properties);
        }
        let half = vk::ComponentTypeKHR::FLOAT16;
        let shapes = shapes.ok()?.into_iter().filter(|shape| {
            let types = [shape.a_type, shape.b_type, shape.c_type, shape.result_type];
            let square = shape.m_size == shape.n_size && shape.n_size == shape.k_size;
            let known = [8, 16].contains(&shape.m_size);
            types == [half; 4] && square && known && shape.scope == vk::ScopeKHR::SUBGROUP
        });
        let side = shapes.map(|shape| shape.m_size).max()?;
        Some(Cooperative {
            side,
            lanes: subgroup.subgroup_size,
        })
    }

    #[allow(unsafe_code)]
    fn pipeline(&self, words: &[u32]) -> Result<vk::Pipeline, vk::Result> {
        let info = vk::ShaderModuleCreateInfo::default().code(words);
        // SAFETY: the device is open, and the words are SPIR-V that the shader compiler has validated.
        let module = unsafe { self.device.create_shader_module(&info, None) }?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(c"main");
        let info = [vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(self.pipeline_layout)];
        let cache = vk::PipelineCache::null();
        // SAFETY: as above.
        let made = unsafe { self.device.create_compute_pipelines(cache, &info, None) };
        // SAFETY: a pipeline does not need its module any more.
        unsafe { self.device.destroy_shader_module(module, None) };
        let made = made.map_err(|(_, result)| result)?;
        made.into_iter().next().ok_or(vk::Result::ERROR_UNKNOWN)
    }

    /// Whether matrix products run on cooperative matrices.
    #[must_use]
    pub const fn has_matrix_units(&self) -> bool {
        self.cooperative.is_some()
    }

    /// Makes the next call find the device lost.
    pub fn lose(&self) {
        self.lost.set(true);
    }

    #[allow(unsafe_code)]
    fn buffer(
        &self,
        scope: &mut Scope<'_>,
        bytes: u64,
        usage: vk::BufferUsageFlags,
        wanted: &[vk::MemoryPropertyFlags],
        held: Option<Held>,
    ) -> Result<usize, BackendError> {
        let failed = |result| error(result, bytes);
        let info = vk::BufferCreateInfo::default().size(bytes).usage(usage);
        // SAFETY: the device is open. The scope destroys the buffer and its memory.
        let buffer = unsafe { self.device.create_buffer(&info, None) }.map_err(failed)?;
        scope.buffers.push((buffer, vk::DeviceMemory::null(), held));
        let index = scope.buffers.len() - 1;
        // SAFETY: the buffer is new.
        let needs = unsafe { self.device.get_buffer_memory_requirements(buffer) };
        let types = &self.memory.memory_types[..self.memory.memory_type_count as usize];
        let fitting = wanted.iter().find_map(|flags| {
            let mut types = (0u32..).zip(types);
            let found = types.find(|(index, kind)| {
                needs.memory_type_bits >> index & 1 == 1 && kind.property_flags.contains(*flags)
            });
            found.map(|(index, _)| index)
        });
        let fitting = fitting.ok_or(BackendError::AllocationFailed(bytes))?;
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(needs.size)
            .memory_type_index(fitting);
        // SAFETY: the type is one that the buffer accepts, and the memory is bound once.
        unsafe {
            let memory = self.device.allocate_memory(&info, None).map_err(failed)?;
            scope.buffers[index].1 = memory;
            self.device
                .bind_buffer_memory(buffer, memory, 0)
                .map_err(failed)?;
        }
        Ok(index)
    }

    /// Copies `bytes` into memory that the processor can write.
    #[allow(unsafe_code)]
    fn fill(&self, memory: vk::DeviceMemory, bytes: &[u8]) -> Result<(), BackendError> {
        let (all, flags) = (vk::WHOLE_SIZE, vk::MemoryMapFlags::empty());
        // SAFETY: the memory is visible to the processor and coherent, at least as long as the bytes, and not in use by the device.
        unsafe {
            let target = self.device.map_memory(memory, 0, all, flags);
            let target = target.map_err(|result| error(result, 0))?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len());
            self.device.unmap_memory(memory);
        }
        Ok(())
    }

    fn groups(&self, pass: &Pass) -> [u32; 2] {
        match (pass.step, self.cooperative) {
            (Step::Multiply, Some(Cooperative { side, .. })) => {
                let [rows, _, columns, ..] = pass.parameters;
                [columns.div_ceil(side), rows.div_ceil(side)]
            }
            _ => pass.groups,
        }
    }
}

impl Machine for VulkanMachine {
    fn report(&self) -> DeviceReport {
        self.report.clone()
    }

    fn largest_buffer(&self) -> u64 {
        self.largest
    }

    #[allow(unsafe_code)]
    fn execute(
        &self,
        program: &Program<'_>,
        _: Operator,
        meter: &Meter,
        ran: &mut Vec<String>,
    ) -> Result<Vec<u8>, BackendError> {
        if self.lost.get() {
            return Err(BackendError::ContextLost);
        }
        let bytes = program.footprint();
        let failed = |result| error(result, bytes);
        let device = &self.device;
        let mut scope = Scope {
            device,
            buffers: Vec::new(),
            descriptors: vk::DescriptorPool::null(),
            commands: vk::CommandPool::null(),
            fence: vk::Fence::null(),
        };
        let visible =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let local = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        for content in &program.buffers {
            let held = Some(meter.take(content.bytes())?);
            if let Content::Given(given) = content {
                let kinds = [visible | local, visible];
                let index = self.buffer(&mut scope, content.bytes(), storage, &kinds, held)?;
                self.fill(scope.buffers[index].1, given)?;
            } else {
                let usage = storage | vk::BufferUsageFlags::TRANSFER_SRC;
                self.buffer(&mut scope, content.bytes(), usage, &[local], held)?;
            }
        }
        let size = program.buffers[program.output].bytes();
        let cached = visible | vk::MemoryPropertyFlags::HOST_CACHED;
        let held = Some(meter.take(size)?);
        let usage = vk::BufferUsageFlags::TRANSFER_DST;
        let staging = self.buffer(&mut scope, size, usage, &[cached, visible], held)?;
        // The parameters take 256 bytes for each pass, which no budget notices, so they are not metered.
        let mut words = vec![0u8; program.passes.len() * PARAMETERS as usize];
        for (room, pass) in words
            .as_chunks_mut::<{ PARAMETERS as usize }>()
            .0
            .iter_mut()
            .zip(&program.passes)
        {
            for (target, word) in room.as_chunks_mut::<4>().0.iter_mut().zip(pass.parameters) {
                *target = word.to_le_bytes();
            }
        }
        let usage = vk::BufferUsageFlags::UNIFORM_BUFFER;
        let uniform = self.buffer(&mut scope, words.len() as u64, usage, &[visible], None)?;
        self.fill(scope.buffers[uniform].1, &words)?;

        let count = program.passes.len() as u32;
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(count),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(3 * count),
        ];
        let info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(count)
            .pool_sizes(&sizes);
        // SAFETY: the device is open and the structures live until each call returns. All that is made here belongs to the scope or to a pool of it, and the commands use only buffers of the scope, which lives until the fence is signalled.
        unsafe {
            scope.descriptors = device.create_descriptor_pool(&info, None).map_err(failed)?;
            let info = vk::CommandPoolCreateInfo::default().queue_family_index(self.family);
            scope.commands = device.create_command_pool(&info, None).map_err(failed)?;
            let info = vk::FenceCreateInfo::default();
            scope.fence = device.create_fence(&info, None).map_err(failed)?;
            let info = vk::CommandBufferAllocateInfo::default()
                .command_pool(scope.commands)
                .command_buffer_count(1);
            let commands = device.allocate_command_buffers(&info).map_err(failed)?;
            let recorded = commands[0];
            let once = vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT;
            let info = vk::CommandBufferBeginInfo::default().flags(once);
            device
                .begin_command_buffer(recorded, &info)
                .map_err(failed)?;
            let layouts = vec![self.layout; program.passes.len()];
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(scope.descriptors)
                .set_layouts(&layouts);
            let sets = device.allocate_descriptor_sets(&info).map_err(failed)?;
            let compute = vk::PipelineBindPoint::COMPUTE;
            let shader = vk::PipelineStageFlags::COMPUTE_SHADER;
            for ((pass, set), index) in program.passes.iter().zip(sets).zip(0u64..) {
                let whole = |buffer: usize| {
                    [vk::DescriptorBufferInfo::default()
                        .buffer(scope.buffers[buffer].0)
                        .range(vk::WHOLE_SIZE)]
                };
                let parameters = [vk::DescriptorBufferInfo::default()
                    .buffer(scope.buffers[uniform].0)
                    .offset(index * PARAMETERS)
                    .range(PARAMETERS)];
                let bound = [
                    whole(pass.sources[0]),
                    whole(pass.sources[1]),
                    whole(pass.target),
                ];
                let write = |binding, kind, info| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(binding)
                        .descriptor_type(kind)
                        .buffer_info(info)
                };
                let kind = vk::DescriptorType::STORAGE_BUFFER;
                let writes = [
                    write(0, vk::DescriptorType::UNIFORM_BUFFER, &parameters),
                    write(1, kind, &bound[0]),
                    write(2, kind, &bound[1]),
                    write(3, kind, &bound[2]),
                ];
                device.update_descriptor_sets(&writes, &[]);
                let barrier = [vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)];
                let none = vk::DependencyFlags::empty();
                device.cmd_pipeline_barrier(recorded, shader, shader, none, &barrier, &[], &[]);
                device.cmd_bind_pipeline(recorded, compute, self.pipelines[&pass.step]);
                let sets = [set];
                let layout = self.pipeline_layout;
                device.cmd_bind_descriptor_sets(recorded, compute, layout, 0, &sets, &[]);
                let [across, down] = self.groups(pass);
                if across.max(down) > GROUPS_MAX {
                    let reason = format!("{} needs too many workgroups", pass.step.name());
                    return Err(BackendError::Validation(reason));
                }
                device.cmd_dispatch(recorded, across, down, 1);
                note(
                    ran,
                    match pass.step {
                        Step::Multiply if self.has_matrix_units() => MATRIX,
                        step => step.name(),
                    },
                );
            }
            let transfer = vk::PipelineStageFlags::TRANSFER;
            let barrier = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)];
            let none = vk::DependencyFlags::empty();
            device.cmd_pipeline_barrier(recorded, shader, transfer, none, &barrier, &[], &[]);
            let (from, to) = (scope.buffers[program.output].0, scope.buffers[staging].0);
            let whole = [vk::BufferCopy::default().size(size)];
            device.cmd_copy_buffer(recorded, from, to, &whole);
            let host = vk::PipelineStageFlags::HOST;
            let barrier = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ)];
            device.cmd_pipeline_barrier(recorded, transfer, host, none, &barrier, &[], &[]);
            device.end_command_buffer(recorded).map_err(failed)?;
            let submits = [vk::SubmitInfo::default().command_buffers(&commands)];
            device
                .queue_submit(self.queue, &submits, scope.fence)
                .map_err(failed)?;
            // The watchdog outside this worker bounds the wait.
            device
                .wait_for_fences(&[scope.fence], true, u64::MAX)
                .map_err(failed)?;
            let memory = scope.buffers[staging].1;
            let (all, flags) = (vk::WHOLE_SIZE, vk::MemoryMapFlags::empty());
            let source = device.map_memory(memory, 0, all, flags).map_err(failed)?;
            let read = std::slice::from_raw_parts(source.cast::<u8>(), size as usize).to_vec();
            device.unmap_memory(memory);
            Ok(read)
        }
    }
}

/// Opens the Vulkan backend through the loader's library `name`, which is [`driver_library`] outside tests.
///
/// # Errors
/// As for [`VulkanMachine::open`].
pub fn backend(
    name: &str,
    choice: DeviceChoice,
    tile_min: u64,
    meter: Meter,
) -> Result<NativeBackend<VulkanMachine>, BackendError> {
    let name = name.to_owned();
    let open = move || VulkanMachine::open(&name, choice);
    NativeBackend::new(VULKAN, open, tile_min, meter)
}
