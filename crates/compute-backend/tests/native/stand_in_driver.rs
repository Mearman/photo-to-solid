//! A driver library for CUDA and Vulkan that `native::required_backends` builds with `rustc`, so that a backend shows on a host without a GPU that it loads a driver and asks for its devices.
//!
//! `STAND_IN_DEVICES` gives the number of devices when the library is built. Below zero, the driver itself does not start.

#![allow(clippy::missing_safety_doc, non_snake_case)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::mem::transmute;
use std::ptr::null;

/// What a CUDA call returns that this driver does not carry out. No real driver has the number.
const CUDA_REFUSES: c_int = 4242;
/// `VK_ERROR_INCOMPATIBLE_DRIVER`.
const VULKAN_REFUSES: c_int = -9;
const VULKAN_1_3: u32 = 1 << 22 | 3 << 12;
/// The size of `VkPhysicalDeviceProperties`.
const PROPERTIES: usize = 824;

fn devices() -> c_int {
    env!("STAND_IN_DEVICES").parse().unwrap_or(-1)
}

fn cuda() -> c_int {
    if devices() < 0 { CUDA_REFUSES } else { 0 }
}

#[unsafe(no_mangle)]
pub extern "C" fn cuInit(_flags: c_uint) -> c_int {
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDriverGetVersion(version: *mut c_int) -> c_int {
    // SAFETY: the caller gives the address of a number, and so for every such call below.
    unsafe { version.write(1) };
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDeviceGetCount(count: *mut c_int) -> c_int {
    unsafe { count.write(devices().max(0)) };
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDeviceGet(device: *mut c_int, _index: c_int) -> c_int {
    unsafe { device.write(0) };
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDeviceGetName(
    name: *mut c_char,
    _length: c_int,
    _device: c_int,
) -> c_int {
    unsafe { name.write(0) };
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDeviceGetAttribute(
    value: *mut c_int,
    _which: c_int,
    _device: c_int,
) -> c_int {
    unsafe { value.write(9) };
    cuda()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cuDeviceTotalMem_v2(bytes: *mut usize, _device: c_int) -> c_int {
    unsafe { bytes.write(1 << 30) };
    cuda()
}

/// Exports calls that this driver refuses, whatever their arguments are. The C convention lets a function ignore them.
macro_rules! refused {
    ($($name:ident)*) => {
        $(#[unsafe(no_mangle)]
        pub extern "C" fn $name() -> c_int {
            CUDA_REFUSES
        })*
    };
}

refused! {
    cuCtxCreate_v2 cuCtxDestroy_v2 cuCtxSetCurrent cuCtxSynchronize cuModuleLoadDataEx cuModuleGetFunction
    cuMemAlloc_v2 cuMemFree_v2 cuMemcpyHtoD_v2 cuMemcpyDtoH_v2 cuLaunchKernel
}

unsafe extern "system" fn create_instance(
    _info: *const c_void,
    _allocator: *const c_void,
    instance: *mut usize,
) -> c_int {
    if devices() < 0 {
        return VULKAN_REFUSES;
    }
    unsafe { instance.write(1) };
    0
}

extern "system" fn destroy_instance(_instance: usize, _allocator: *const c_void) {}

unsafe extern "system" fn enumerate_devices(
    _instance: usize,
    count: *mut u32,
    list: *mut usize,
) -> c_int {
    let all = devices().max(0) as u32;
    unsafe {
        count.write(all);
        if !list.is_null() {
            (0..all as usize).for_each(|index| list.add(index).write(index + 1));
        }
    }
    0
}

unsafe extern "system" fn properties(_device: usize, properties: *mut u32) {
    unsafe {
        properties.cast::<u8>().write_bytes(0, PROPERTIES);
        properties.write(VULKAN_1_3);
        // `deviceType` is that of a discrete GPU.
        properties.add(4).write(2);
    }
}

unsafe extern "system" fn queues(_device: usize, count: *mut u32, list: *mut [u32; 6]) {
    unsafe {
        count.write(1);
        if !list.is_null() {
            // The only family takes compute work.
            list.write([2, 1, 0, 1, 1, 1]);
        }
    }
}

unsafe extern "system" fn extensions(
    _device: usize,
    _layer: *const c_char,
    count: *mut u32,
    _list: *mut c_void,
) -> c_int {
    unsafe { count.write(0) };
    0
}

/// Leaves every feature off, so the backend refuses the device by name of what it lacks.
extern "system" fn features(_device: usize, _features: *mut c_void) {}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn vkGetInstanceProcAddr(
    _instance: usize,
    name: *const c_char,
) -> *const c_void {
    // SAFETY: the caller gives a text that ends with a zero, and calls each function by the signature that its name has in Vulkan.
    unsafe {
        match CStr::from_ptr(name).to_bytes() {
            b"vkCreateInstance" => {
                transmute::<unsafe extern "system" fn(_, _, _) -> _, _>(create_instance)
            }
            b"vkDestroyInstance" => transmute::<extern "system" fn(_, _), _>(destroy_instance),
            b"vkEnumeratePhysicalDevices" => {
                transmute::<unsafe extern "system" fn(_, _, _) -> _, _>(enumerate_devices)
            }
            b"vkGetPhysicalDeviceProperties" => {
                transmute::<unsafe extern "system" fn(_, _), _>(properties)
            }
            b"vkGetPhysicalDeviceQueueFamilyProperties" => {
                transmute::<unsafe extern "system" fn(_, _, _), _>(queues)
            }
            b"vkEnumerateDeviceExtensionProperties" => {
                transmute::<unsafe extern "system" fn(_, _, _, _) -> _, _>(extensions)
            }
            b"vkGetPhysicalDeviceFeatures2" => transmute::<extern "system" fn(_, _), _>(features),
            _ => null(),
        }
    }
}
