#![no_std]

#[path = "../reservation/adapter/src/lib.rs"]
mod adapter;
#[path = "../anneal/lib.rs"]
mod reservation;

use core::ffi::{c_char, c_void};
use core::ptr::{null, null_mut};

type Handle = *mut c_void;

unsafe extern "C" {
    fn abort() -> !;
    fn napi_create_function(
        env: Handle,
        name: *const c_char,
        length: usize,
        callback: unsafe extern "C" fn(Handle, Handle) -> Handle,
        data: Handle,
        result: *mut Handle,
    ) -> i32;
    fn napi_get_cb_info(
        env: Handle,
        info: Handle,
        argc: *mut usize,
        argv: *mut Handle,
        this: *mut Handle,
        data: *mut Handle,
    ) -> i32;
    fn napi_get_value_uint32(env: Handle, value: Handle, result: *mut u32) -> i32;
    fn napi_get_value_bool(env: Handle, value: Handle, result: *mut bool) -> i32;
    fn napi_get_boolean(env: Handle, value: bool, result: *mut Handle) -> i32;
}

unsafe extern "C" fn reserve(env: Handle, info: Handle) -> Handle {
    let mut args = [null_mut(); 3];
    let mut count = args.len();
    let (mut capacity, mut used, mut duplicate) = (0, 0, false);
    let mut result = null_mut();
    unsafe {
        if napi_get_cb_info(
            env,
            info,
            &mut count,
            args.as_mut_ptr(),
            null_mut(),
            null_mut(),
        ) != 0
            || count != args.len()
            || napi_get_value_uint32(env, args[0], &mut capacity) != 0
            || napi_get_value_uint32(env, args[1], &mut used) != 0
            || napi_get_value_bool(env, args[2], &mut duplicate) != 0
        {
            return null_mut();
        }
        let accepted = reservation::can_reserve(adapter::available(capacity, used), duplicate);
        napi_get_boolean(env, accepted, &mut result);
    }
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_register_module_v1(env: Handle, _: Handle) -> Handle {
    let mut result = null_mut();
    unsafe { napi_create_function(env, null(), 0, reserve, null_mut(), &mut result) };
    result
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { abort() }
}
