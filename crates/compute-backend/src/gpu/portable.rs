//! The portable GPU backend: WGSL through `wgpu` (`A-026`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport,
    KernelCall, KernelOutput, contract_version,
};
use core_contracts::names::ComponentKind;

use super::{Allowance, Content, Pass, Program, Real, Step};
use crate::kernel::Kernel;
use crate::meter::{Held, Meter};

/// The identifier of this backend.
pub const WGPU: &str = "wgpu";

/// How a backend is set up. The default is what an application uses.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The smallest binding that a tile needs: the threshold `tile_min`.
    pub tile_min: u64,
    /// Whether `shader-f16` is used where the adapter has it.
    pub half: bool,
    /// Limits below the adapter's own, for the largest buffer and the largest binding.
    pub reduced: Option<(u64, u64)>,
    /// Whether only a software adapter will do.
    pub software: bool,
    /// `mobile_chunk_max` where the host counts as a mobile browser. Every buffer that a step writes stays below it.
    pub chunk_max: Option<u64>,
    /// Texts that take the place of a step's own.
    pub texts: BTreeMap<Step, String>,
}

impl Settings {
    /// The settings of an application whose tiles need `tile_min` bytes.
    #[must_use]
    pub const fn new(tile_min: u64) -> Self {
        Self {
            tile_min,
            half: true,
            reduced: None,
            software: false,
            chunk_max: None,
            texts: BTreeMap::new(),
        }
    }
}

/// The largest buffer and binding of an adapter or a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Granted {
    /// `maxBufferSize` in bytes.
    pub buffer: u64,
    /// `maxStorageBufferBindingSize` in bytes.
    pub binding: u64,
}

struct Open {
    device: wgpu::Device,
    queue: wgpu::Queue,
    lost: Arc<AtomicBool>,
    layout: wgpu::BindGroupLayout,
    pipelines: RefCell<BTreeMap<(Step, Real), wgpu::ComputePipeline>>,
    granted: Granted,
    half: bool,
}

/// Runs every kernel through `wgpu`.
pub struct PortableBackend {
    settings: Settings,
    adapter: RefCell<wgpu::Adapter>,
    open: RefCell<Rc<Open>>,
    meter: Meter,
    dispatched: RefCell<Vec<String>>,
}

fn limits(adapter: &wgpu::Adapter) -> Granted {
    let limits = adapter.limits();
    Granted {
        buffer: limits.max_buffer_size,
        binding: limits.max_storage_buffer_binding_size,
    }
}

/// Opens the interface. WebGL has no storage buffers for a compute shader, so it is never asked for.
fn open_instance() -> wgpu::Instance {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::PRIMARY;
    // Opening a Metal device probes indirect command buffers unless this flag is set, and the simulator ends the process at that probe.
    if cfg!(target_abi = "sim") {
        descriptor.flags |= wgpu::InstanceFlags::STRICT_WEBGPU_COMPLIANCE;
    }
    // The driver of the Android Emulator crashes when an object of the device gets a name, which only this flag asks for.
    if cfg!(target_os = "android") {
        descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
    }
    wgpu::Instance::new(descriptor)
}

/// The interface of this process. Drivers do not all survive that one thread closes it while another opens it, so it stays open.
#[cfg(not(target_family = "wasm"))]
fn instance() -> wgpu::Instance {
    static INSTANCE: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(open_instance).clone()
}

#[cfg(target_family = "wasm")]
fn instance() -> wgpu::Instance {
    open_instance()
}

async fn adapter(settings: &Settings) -> Result<wgpu::Adapter, BackendError> {
    let instance = instance();
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: settings.software,
        ..Default::default()
    };
    let found = instance.request_adapter(&options).await;
    found.map_err(|error| BackendError::Unavailable(error.to_string()))
}

impl Open {
    async fn new(adapter: &wgpu::Adapter, settings: &Settings) -> Result<Self, BackendError> {
        let own = limits(adapter);
        let granted = settings.reduced.map_or(own, |(buffer, binding)| Granted {
            buffer: own.buffer.min(buffer),
            binding: own.binding.min(binding),
        });
        let least = granted.buffer.min(granted.binding);
        if least < settings.tile_min {
            return Err(BackendError::LimitTooLow {
                needed: settings.tile_min,
                granted: least,
            });
        }
        let half = settings.half && adapter.features().contains(wgpu::Features::SHADER_F16);
        let mut required_features = wgpu::Features::empty();
        required_features.set(wgpu::Features::SHADER_F16, half);
        let mut required_limits = adapter.limits();
        required_limits.max_buffer_size = granted.buffer;
        required_limits.max_storage_buffer_binding_size = granted.binding;
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("photo-to-solid"),
            required_features,
            required_limits,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor)
            .await
            .map_err(|error| BackendError::Unavailable(error.to_string()))?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lost);
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::SeqCst));
        // Every call is made inside an error scope, so an error outside one can only follow a loss. It must not end the process.
        device.on_uncaptured_error(Arc::new(|_| {}));
        let limits = device.limits();
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, storage(true)),
                entry(2, storage(true)),
                entry(3, storage(false)),
            ],
        });
        Ok(Self {
            queue,
            lost,
            layout,
            pipelines: RefCell::default(),
            // WebGPU grants its default limits to a request for less, so a reduced limit binds the plan and not the device.
            granted: Granted {
                buffer: limits.max_buffer_size.min(granted.buffer),
                binding: limits.max_storage_buffer_binding_size.min(granted.binding),
            },
            half,
            device,
        })
    }

    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Runs `work` and returns the first error that the device reports for it.
    async fn scoped<T>(
        &self,
        work: impl FnOnce() -> T,
        named: impl Fn(String) -> BackendError,
        bytes: u64,
    ) -> Result<T, BackendError> {
        let scopes = [
            wgpu::ErrorFilter::Internal,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Validation,
        ];
        let guards = scopes.map(|filter| self.device.push_error_scope(filter));
        let done = work();
        let mut errors = Vec::new();
        for guard in guards.into_iter().rev() {
            errors.push(guard.pop());
        }
        let mut found = None;
        for error in errors {
            let error = error.await;
            found = found.or(error);
        }
        if self.is_lost() {
            return Err(BackendError::ContextLost);
        }
        match found {
            None => Ok(done),
            Some(wgpu::Error::OutOfMemory { .. }) => Err(BackendError::AllocationFailed(bytes)),
            Some(wgpu::Error::Validation { description, .. }) => Err(named(description)),
            Some(wgpu::Error::Internal { description, .. }) => {
                Err(BackendError::Opaque(description))
            }
        }
    }

    async fn pipeline(
        &self,
        step: Step,
        real: Real,
        settings: &Settings,
    ) -> Result<wgpu::ComputePipeline, BackendError> {
        let known = self.pipelines.borrow().get(&(step, real)).cloned();
        if let Some(pipeline) = known {
            return Ok(pipeline);
        }
        let own = settings.texts.get(&step).cloned();
        let text = own.unwrap_or_else(|| step.wgsl(real));
        let create = || {
            let source = wgpu::ShaderSource::Wgsl(text.into());
            let module = wgpu::ShaderModuleDescriptor {
                label: Some(step.name()),
                source,
            };
            let module = self.device.create_shader_module(module);
            let layout = wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&self.layout)],
                immediate_size: 0,
            };
            let layout = self.device.create_pipeline_layout(&layout);
            let descriptor = wgpu::ComputePipelineDescriptor {
                label: Some(step.name()),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            };
            (self.device.create_compute_pipeline(&descriptor), module)
        };
        let described = |error| BackendError::Pipeline(format!("{}: {error}", step.name()));
        let made = Cell::new(None);
        let scoped = self
            .scoped(
                || {
                    let (pipeline, module) = create();
                    made.set(Some(module));
                    pipeline
                },
                described,
                0,
            )
            .await;
        let pipeline = match (scoped, made.take()) {
            // The message of the shader's own compiler is only there.
            (Err(BackendError::Pipeline(reason)), Some(module)) => {
                let information = module.get_compilation_info().await;
                let said = information
                    .messages
                    .into_iter()
                    .map(|message| message.message);
                let said: Vec<_> = said.collect();
                return Err(BackendError::Pipeline(format!(
                    "{reason} {}",
                    said.join("; ")
                )));
            }
            (scoped, _) => scoped?,
        };
        let known = pipeline.clone();
        self.pipelines.borrow_mut().insert((step, real), known);
        Ok(pipeline)
    }
}

/// A buffer whose bytes the meter has counted before it was made.
struct Metered {
    buffer: wgpu::Buffer,
    _held: Held,
}

impl Drop for Metered {
    fn drop(&mut self) {
        // A browser would otherwise keep the memory until it collects its garbage.
        self.buffer.destroy();
    }
}

impl PortableBackend {
    /// Asks the host for an adapter and a device.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the interface's own reason if there is none, and [`BackendError::LimitTooLow`] if it grants less than a tile needs.
    pub async fn new(settings: Settings, meter: Meter) -> Result<Self, BackendError> {
        let adapter = adapter(&settings).await?;
        let open = Open::new(&adapter, &settings).await?;
        Ok(Self {
            settings,
            adapter: RefCell::new(adapter),
            open: RefCell::new(Rc::new(open)),
            meter,
            dispatched: RefCell::default(),
        })
    }

    /// The limits of the adapter itself.
    #[must_use]
    pub fn adapter_limits(&self) -> Granted {
        limits(&self.adapter.borrow())
    }

    /// The limits of the device.
    #[must_use]
    pub fn granted(&self) -> Granted {
        self.open.borrow().granted
    }

    /// Whether matrices are computed in FP16.
    #[must_use]
    pub fn uses_half(&self) -> bool {
        self.open.borrow().half
    }

    /// The interface beneath `wgpu`, such as `vulkan` or `webgpu`.
    #[must_use]
    pub fn interface(&self) -> String {
        self.adapter.borrow().get_info().backend.to_string()
    }

    /// Takes the names of the kernels that ran since the last call.
    #[must_use]
    pub fn take_dispatched(&self) -> Vec<String> {
        self.dispatched.take()
    }

    /// Ends the device, as a driver does that is reset.
    pub fn destroy(&self) {
        let open = Rc::clone(&self.open.borrow());
        open.device.destroy();
        open.lost.store(true, Ordering::SeqCst);
    }

    fn allowance(&self) -> Allowance {
        let open = self.open.borrow();
        let buffer = open.granted.buffer.min(open.granted.binding);
        let written = self.settings.chunk_max.map_or(u64::MAX, |chunk| chunk - 1);
        Allowance {
            real: if open.half { Real::Half } else { Real::Single },
            buffer,
            scratch: self.settings.tile_min.min(written),
        }
    }

    async fn run(&self, call: KernelCall<'_>) -> Result<KernelOutput, BackendError> {
        let open = Rc::clone(&self.open.borrow());
        if open.is_lost() {
            return Err(BackendError::ContextLost);
        }
        let program = Program::new(&call, self.allowance())?;
        let mut pipelines = BTreeMap::new();
        for pass in &program.passes {
            let pipeline = open
                .pipeline(pass.step, program.real, &self.settings)
                .await?;
            pipelines.insert(pass.step, pipeline);
        }
        // Every byte is counted before the first buffer is made.
        let mut held = Vec::new();
        for content in &program.buffers {
            held.push(self.meter.take(content.bytes())?);
        }
        let size = program.buffers[program.output].bytes();
        let staging = self.meter.take(size)?;
        let submit = || {
            let create = |size, usage| {
                open.device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
            let made = program.buffers.iter().zip(held).map(|(content, _held)| {
                let usage = storage | wgpu::BufferUsages::COPY_SRC;
                let buffer = create(content.bytes(), usage);
                if let Content::Given(bytes) = content {
                    open.queue.write_buffer(&buffer, 0, bytes);
                }
                Metered { buffer, _held }
            });
            let made: Vec<_> = made.collect();
            let usage = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
            let staging = Metered {
                buffer: create(size, usage),
                _held: staging,
            };
            let mut encoder = open.device.create_command_encoder(&Default::default());
            for pass in &program.passes {
                encode(&open, &mut encoder, pass, &made, &pipelines[&pass.step]);
            }
            let output = &made[program.output].buffer;
            encoder.copy_buffer_to_buffer(output, 0, &staging.buffer, 0, size);
            open.queue.submit([encoder.finish()]);
            (made, staging)
        };
        let (made, staging) = open
            .scoped(submit, BackendError::Validation, program.footprint())
            .await?;
        let mapped = Signal::default();
        let settled = mapped.clone();
        staging
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                settled.set(result.is_ok());
            });
        // A browser refuses to wait, and its event loop settles the signal by itself.
        let how = if cfg!(target_family = "wasm") {
            wgpu::PollType::Poll
        } else {
            wgpu::PollType::wait_indefinitely()
        };
        let polled = open.device.poll(how);
        let read = polled.is_ok() && mapped.await;
        drop(made);
        if open.is_lost() {
            return Err(BackendError::ContextLost);
        }
        if !read {
            return Err(BackendError::Opaque("the output cannot be read".to_owned()));
        }
        let view = staging.buffer.slice(..).get_mapped_range();
        let view = view.map_err(|error| BackendError::Opaque(error.to_string()))?;
        let (bytes, number) = program.split(&view);
        drop(view);
        staging.buffer.unmap();
        self.dispatched.borrow_mut().push(call.kernel.to_owned());
        Ok(KernelOutput {
            bytes,
            completion: Completion::Number(number),
        })
    }

    async fn renew(&self) -> Result<(), BackendError> {
        // A lost device consumes its adapter in a browser, so both are asked for again.
        let adapter = adapter(&self.settings).await?;
        let open = Open::new(&adapter, &self.settings).await?;
        self.adapter.replace(adapter);
        self.open.replace(Rc::new(open));
        Ok(())
    }
}

fn encode(
    open: &Open,
    encoder: &mut wgpu::CommandEncoder,
    pass: &Pass,
    buffers: &[Metered],
    pipeline: &wgpu::ComputePipeline,
) {
    let words: Vec<u8> = pass
        .parameters
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    // 32 bytes for each pass are below what any budget notices, so they are not metered.
    let uniform = open.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: words.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    open.queue.write_buffer(&uniform, 0, &words);
    let bound = [
        &uniform,
        &buffers[pass.sources[0]].buffer,
        &buffers[pass.sources[1]].buffer,
        &buffers[pass.target].buffer,
    ];
    let mut entries = Vec::new();
    for (binding, buffer) in (0..).zip(bound) {
        entries.push(wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        });
    }
    let group = open.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &open.layout,
        entries: &entries,
    });
    let mut compute = encoder.begin_compute_pass(&Default::default());
    compute.set_pipeline(pipeline);
    compute.set_bind_group(0, &group, &[]);
    compute.dispatch_workgroups(pass.groups[0], pass.groups[1], 1);
}

impl Component for PortableBackend {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: WGPU.to_owned(),
            contract: contract_version(ComponentKind::ComputeBackend),
        }
    }
}

impl ComputeBackend for PortableBackend {
    fn kernels(&self) -> Vec<String> {
        Kernel::every().map(Kernel::name).collect()
    }

    fn device(&self) -> DeviceReport {
        let info = self.adapter.borrow().get_info();
        DeviceReport {
            rank: BackendRank::PortableGpu,
            device: format!("{} through {}", info.name, info.backend),
            // Metal and a browser name no driver, since it changes only with the system or the browser itself.
            version: Some(
                match format!("{} {}", info.driver, info.driver_info).trim() {
                    "" => "part of the system".to_owned(),
                    driver => driver.to_owned(),
                },
            ),
            software: info.device_type == wgpu::DeviceType::Cpu,
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        Some(self.allowance().buffer)
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        let program = Program::new(call, self.allowance());
        program.map_or(0, |program| program.footprint())
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(self.renew())
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(self.run(call))
    }
}

/// A value that a callback sets once and a future waits for.
#[derive(Clone, Default)]
struct Signal(Arc<Mutex<(Option<bool>, Option<Waker>)>>);

impl Signal {
    fn set(&self, value: bool) {
        if let Ok(mut state) = self.0.lock() {
            state.0 = Some(value);
            if let Some(waker) = state.1.take() {
                waker.wake();
            }
        }
    }
}

impl Future for Signal {
    type Output = bool;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<bool> {
        let Ok(mut state) = self.0.lock() else {
            return Poll::Ready(false);
        };
        match state.0 {
            Some(value) => Poll::Ready(value),
            None => {
                state.1 = Some(context.waker().clone());
                Poll::Pending
            }
        }
    }
}
