//! The CPU backend of a browser. Its threads are workers that each run this module with memory of its own, and take their tasks, inputs, and outputs from shared memory. Without shared memory it runs in the stage's own worker (`A-026`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput,
};
use js_sys::{Array, Atomics, Function, Int32Array, Promise, SharedArrayBuffer, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, Worker, WorkerOptions, WorkerType};

use super::CpuBackend;
use super::steal::{Shares, StealOrder, serve};
use super::vector::{Inputs, task};
use crate::kernel::{Checked, bytes};

/// Whether this worker can share memory with others.
#[must_use]
pub fn has_threads() -> bool {
    let global = js_sys::global();
    let shared = js_sys::Reflect::get(&global, &"SharedArrayBuffer".into());
    let isolated = js_sys::Reflect::get(&global, &"crossOriginIsolated".into());
    shared.is_ok_and(|shared| shared.is_function())
        && isolated.is_ok_and(|isolated| isolated.is_truthy())
}

/// The shares of the workers, each in one shared number with its start in the upper and its end in the lower half.
struct SharedShares {
    numbers: Int32Array,
    workers: u32,
}

/// The most tasks of one dispatch that the shared numbers can count.
const TASKS_MAX: u32 = 0x7fff;

const fn pack((start, end): (u32, u32)) -> i32 {
    (start << 16 | end) as i32
}

const fn unpack(share: i32) -> (u32, u32) {
    (share as u32 >> 16, share as u32 & 0xffff)
}

impl Shares for SharedShares {
    fn workers(&self) -> u32 {
        self.workers
    }

    fn change(
        &self,
        worker: u32,
        change: &dyn Fn(u32, u32) -> Option<(u32, u32)>,
    ) -> Option<(u32, u32)> {
        // The index is in range and the array is one of integers, the only things that these calls could refuse.
        let mut seen = Atomics::load(&self.numbers, worker).ok()?;
        loop {
            let (start, end) = unpack(seen);
            let next = pack(change(start, end)?);
            let found = Atomics::compare_exchange(&self.numbers, worker, seen, next).ok()?;
            if found == seen {
                return Some((start, end));
            }
            seen = found;
        }
    }
}

fn text(error: &JsValue) -> String {
    let message = js_sys::Reflect::get(error, &"message".into());
    let message = message.ok().and_then(|message| message.as_string());
    message.unwrap_or_else(|| format!("{error:?}"))
}

fn opaque(error: &JsValue) -> BackendError {
    BackendError::Opaque(text(error))
}

/// Workers that wait for dispatches.
struct Pool {
    workers: Vec<Worker>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.workers.iter().for_each(Worker::terminate);
    }
}

/// The next message of a worker, or its error.
fn reply(worker: &Worker) -> Promise {
    let mut listen = |done: Function, failed: Function| {
        let heard = Closure::once_into_js(move |event: MessageEvent| {
            drop(done.call1(&JsValue::NULL, &event.data()));
        });
        worker.set_onmessage(Some(heard.unchecked_ref()));
        let broken = Closure::once_into_js(move |event: JsValue| {
            drop(failed.call1(&JsValue::NULL, &event));
        });
        worker.set_onerror(Some(broken.unchecked_ref()));
    };
    Promise::new(&mut listen)
}

impl Pool {
    /// Starts `count` workers with the module script at `address`, which must call [`kernel_worker`] and post any message once it listens.
    async fn start(address: &str, count: u32) -> Result<Self, BackendError> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let mut pool = Self {
            workers: Vec::new(),
        };
        let mut ready = Vec::new();
        for _ in 0..count {
            let worker = Worker::new_with_options(address, &options);
            let worker = worker.map_err(|error| opaque(&error))?;
            ready.push(reply(&worker));
            pool.workers.push(worker);
        }
        for started in ready {
            JsFuture::from(started)
                .await
                .map_err(|error| opaque(&error))?;
        }
        Ok(pool)
    }
}

/// The CPU backend of a stage in a browser.
pub struct WebCpuBackend {
    inner: CpuBackend,
    address: String,
    order: StealOrder,
    pool: RefCell<Option<Rc<Pool>>>,
    steals: Cell<u32>,
}

impl WebCpuBackend {
    /// A backend whose workers run the module script at `address`. It uses more than one only where memory can be shared.
    #[must_use]
    pub fn new(address: &str, workers: u32, order: StealOrder) -> Self {
        let workers = if has_threads() { workers } else { 1 };
        let inner = CpuBackend::new();
        inner.set_workers(workers);
        Self {
            inner,
            address: address.to_owned(),
            order,
            pool: RefCell::default(),
            steals: Cell::new(0),
        }
    }

    /// The number of workers that it uses.
    #[must_use]
    pub fn workers(&self) -> u32 {
        self.inner.workers()
    }

    /// How often one worker has taken tasks from another.
    #[must_use]
    pub const fn steals(&self) -> u32 {
        self.steals.get()
    }

    async fn run(&self, call: KernelCall<'_>) -> Result<KernelOutput, BackendError> {
        let checked = Checked::new(&call)?;
        let tasks = checked.rows / rows_together(&checked);
        let workers = self.workers().min(tasks);
        if workers < 2 || tasks > TASKS_MAX {
            return self.inner.run_on(&call, 1);
        }
        let known = self.pool.borrow().clone();
        let pool = match known {
            Some(pool) => pool,
            None => {
                let started = Pool::start(&self.address, self.workers()).await?;
                let started = Rc::new(started);
                self.pool.replace(Some(Rc::clone(&started)));
                started
            }
        };
        // The shares come first, and then each input and the output from a multiple of 8 bytes.
        let mut places = Vec::new();
        let mut size = (workers * 4).next_multiple_of(8);
        for length in call
            .inputs
            .iter()
            .map(|input| input.len() as u64)
            .chain([call.output_bytes])
        {
            places.push(size);
            let length = u32::try_from(length)
                .ok()
                .and_then(|length| length.checked_next_multiple_of(8));
            let end = length.and_then(|length| size.checked_add(length));
            size = end.ok_or(BackendError::AllocationFailed(call.output_bytes))?;
        }
        let shared = SharedArrayBuffer::new(size);
        let shares = Int32Array::new_with_byte_offset_and_length(&shared, 0, workers);
        for worker in 0..workers {
            let share = self.order.first_share(tasks, workers, worker);
            shares.set_index(worker, pack(share));
        }
        for (input, place) in call.inputs.iter().zip(&places) {
            let length = input.len() as u32;
            Uint8Array::new_with_byte_offset_and_length(&shared, *place, length).copy_from(input);
        }
        let lengths = call.inputs.iter().map(|input| input.len() as u32);
        let lengths = lengths.chain([call.output_bytes as u32]);
        let shift = match self.order {
            StealOrder::Even => -1,
            StealOrder::Forced(shift) => shift as i32,
        };
        let mut answers = Vec::new();
        for (index, worker) in (0u32..).zip(pool.workers.iter().take(workers as usize)) {
            let message = Array::new();
            message.push(&shared);
            message.push(&call.kernel.into());
            message.push(&numbers(call.parameters.iter().copied()));
            message.push(&numbers(places.iter().copied()));
            message.push(&numbers(lengths.clone()));
            message.push(&numbers([index, workers].into_iter()));
            message.push(&shift.into());
            answers.push(reply(worker));
            worker
                .post_message(&message)
                .map_err(|error| opaque(&error))?;
        }
        for answer in answers {
            let stolen = JsFuture::from(answer).await;
            let stolen = stolen.map_err(|error| opaque(&error))?;
            let stolen = stolen
                .as_f64()
                .ok_or_else(|| BackendError::Opaque("a kernel worker failed".to_owned()))?;
            self.steals.set(self.steals.get() + stolen as u32);
        }
        let output = places.last().copied().unwrap_or_default();
        let output =
            Uint8Array::new_with_byte_offset_and_length(&shared, output, call.output_bytes as u32);
        Ok(KernelOutput {
            bytes: output.to_vec(),
            completion: Completion::Number(call.submission),
        })
    }
}

fn numbers(values: impl Iterator<Item = u32>) -> Array {
    values.map(JsValue::from).collect()
}

const fn rows_together(call: &Checked<'_>) -> u32 {
    match call.kernel.operator {
        crate::kernel::Operator::Attention => call.shape[0],
        _ => 1,
    }
}

/// Carries out one message of [`WebCpuBackend`] and returns how often this worker robbed another, or `None` if the message is none.
fn carry_out(message: &JsValue) -> Option<u32> {
    let message: &Array = message.dyn_ref()?;
    let shared: SharedArrayBuffer = message.get(0).dyn_into().ok()?;
    let kernel = message.get(1).as_string()?;
    let list = |index: u32| -> Vec<u32> {
        let values = Array::from(&message.get(index)).into_iter();
        values
            .filter_map(|value| value.as_f64())
            .map(|value| value as u32)
            .collect()
    };
    let (parameters, places, lengths) = (list(2), list(3), list(4));
    let [worker, workers] = list(5).try_into().ok()?;
    let order = match message.get(6).as_f64()? as i32 {
        -1 => StealOrder::Even,
        shift => StealOrder::Forced(shift as u32),
    };
    let (output, places) = places.split_last()?;
    let (output_bytes, lengths) = lengths.split_last()?;
    let copies: Vec<Vec<u8>> = places
        .iter()
        .zip(lengths)
        .map(|(place, length)| {
            Uint8Array::new_with_byte_offset_and_length(&shared, *place, *length).to_vec()
        })
        .collect();
    let inputs: Vec<&[u8]> = copies.iter().map(Vec::as_slice).collect();
    let call = KernelCall {
        kernel: &kernel,
        inputs: &inputs,
        parameters: &parameters,
        output_bytes: u64::from(*output_bytes),
        submission: 0,
    };
    let checked = Checked::new(&call).ok()?;
    let inputs = Inputs::new(checked);
    let shares = SharedShares {
        numbers: Int32Array::new_with_byte_offset_and_length(&shared, 0, workers),
        workers,
    };
    let size = inputs.rows_together() * checked.outputs();
    let path = CpuBackend::new().path();
    let part = RefCell::new(vec![0.0; size as usize]);
    Some(serve(&shares, worker, order, &|number| {
        let mut part = part.borrow_mut();
        task(path, &inputs, number, &mut part);
        let place = output + number * size * 4;
        Uint8Array::new_with_byte_offset_and_length(&shared, place, size * 4)
            .copy_from(&bytes(&part));
    }))
}

/// Makes the calling worker one of a [`WebCpuBackend`]'s. Its script then posts a message to say that it listens.
///
/// # Errors
/// Returns the browser's error.
pub fn kernel_worker() -> Result<(), JsValue> {
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let answering = scope.clone();
    let heard = Closure::<dyn Fn(MessageEvent)>::new(move |event: MessageEvent| {
        let stolen = carry_out(&event.data());
        let answer = stolen.map_or(JsValue::NULL, JsValue::from);
        // A stage that is gone has ended this worker or is about to.
        drop(answering.post_message(&answer));
    });
    scope.set_onmessage(Some(heard.as_ref().unchecked_ref()));
    // The worker listens for as long as it lives.
    heard.forget();
    Ok(())
}

impl Component for WebCpuBackend {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ComputeBackend for WebCpuBackend {
    fn kernels(&self) -> Vec<String> {
        self.inner.kernels()
    }

    fn device(&self) -> DeviceReport {
        self.inner.device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    /// Each worker copies the inputs, which also lie in the shared memory beside the output.
    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        let workers = u64::from(self.workers());
        let inputs: u64 = call.inputs.iter().map(|input| input.len() as u64).sum();
        let shared = if workers > 1 {
            (workers + 1) * inputs + call.output_bytes
        } else {
            0
        };
        shared + workers * self.inner.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(self.run(call))
    }
}
