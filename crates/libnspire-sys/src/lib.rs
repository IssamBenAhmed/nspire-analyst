#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_int, c_void};

pub use libusb1_sys::libusb_device_handle;

pub const NSPIRE_ERR_SUCCESS: c_int = 0;
pub const NSPIRE_ERR_TIMEOUT: c_int = 1;
pub const NSPIRE_ERR_NOMEM: c_int = 2;
pub const NSPIRE_ERR_INVALID: c_int = 3;
pub const NSPIRE_ERR_LIBUSB: c_int = 4;
pub const NSPIRE_ERR_NODEVICE: c_int = 5;
pub const NSPIRE_ERR_INVALPKT: c_int = 6;
pub const NSPIRE_ERR_NACK: c_int = 7;
pub const NSPIRE_ERR_BUSY: c_int = 8;
pub const NSPIRE_ERR_EXISTS: c_int = 9;
pub const NSPIRE_ERR_NONEXIST: c_int = 10;
pub const NSPIRE_ERR_OSFAILED: c_int = 11;
pub const NSPIRE_ERR_MAX: c_int = 12;

pub const NSPIRE_FILE: c_int = 0;
pub const NSPIRE_DIR: c_int = 1;

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_handle {
    _unused: [u8; 0],
}
pub type nspire_handle_t = nspire_handle;

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo_storage {
    pub free: u64,
    pub total: u64,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo_version {
    pub major: u8,
    pub minor: u8,
    pub build: u16,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo_batt {
    pub status: c_int,
    pub is_charging: u8,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo_lcd {
    pub width: u16,
    pub height: u16,
    pub bbp: u8,
    pub sample_mode: u8,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo_extensions {
    pub file: [c_char; 8],
    pub os: [c_char; 8],
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_devinfo {
    pub storage: nspire_devinfo_storage,
    pub ram: nspire_devinfo_storage,
    pub versions: [nspire_devinfo_version; 3],
    pub hw_type: c_int,
    pub batt: nspire_devinfo_batt,
    pub clock_speed: u8,
    pub lcd: nspire_devinfo_lcd,
    pub extensions: nspire_devinfo_extensions,
    pub device_name: [c_char; 20],
    pub electronic_id: [c_char; 28],
    pub runlevel: c_int,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct nspire_dir_item {
    pub name: [c_char; 240],
    pub size: u64,
    pub date: u64,
    pub type_: c_int,
}

#[repr(C)]
#[derive(Debug)]
pub struct nspire_dir_info {
    pub num: u64,
    pub items: [nspire_dir_item; 0],
}

#[repr(C)]
#[derive(Debug)]
pub struct nspire_image {
    pub width: u16,
    pub height: u16,
    pub bbp: u8,
    pub data: [u8; 0],
}

pub type nspire_callback = Option<unsafe extern "C" fn(usize, *mut c_void)>;

extern "C" {
    pub fn nspire_strerror(error: c_int) -> *const c_char;

    pub fn nspire_init(
        ptr: *mut *mut nspire_handle_t,
        dev: *mut libusb_device_handle,
        is_cx2: bool,
    ) -> c_int;
    pub fn nspire_free(ptr: *mut nspire_handle_t);

    pub fn nspire_cx2_set_config(
        ptr: *mut nspire_handle_t,
        packet_size: u32,
        ack_timeout_ms: u32,
        handshake_timeout_ms: u32,
        ack_retries: u32,
        recv_retries: u32,
    );
    pub fn nspire_cx2_set_packet_size(ptr: *mut nspire_handle_t, packet_size: u32);

    pub fn nspire_device_info(
        handle: *mut nspire_handle_t,
        info: *mut nspire_devinfo,
    ) -> c_int;

    pub fn nspire_dirlist(
        handle: *mut nspire_handle_t,
        path: *const c_char,
        out: *mut *mut nspire_dir_info,
    ) -> c_int;
    pub fn nspire_dirlist_free(d: *mut nspire_dir_info);
    pub fn nspire_dir_create(handle: *mut nspire_handle_t, path: *const c_char) -> c_int;
    pub fn nspire_dir_delete(handle: *mut nspire_handle_t, path: *const c_char) -> c_int;
    pub fn nspire_attr(
        handle: *mut nspire_handle_t,
        path: *const c_char,
        item: *mut nspire_dir_item,
    ) -> c_int;

    pub fn nspire_file_write(
        handle: *mut nspire_handle_t,
        path: *const c_char,
        data: *const c_void,
        size: usize,
        cb: nspire_callback,
        cb_data: *mut c_void,
    ) -> c_int;
    pub fn nspire_file_read(
        handle: *mut nspire_handle_t,
        path: *const c_char,
        data: *mut c_void,
        size: usize,
        read_bytes: *mut usize,
        cb: nspire_callback,
        cb_data: *mut c_void,
    ) -> c_int;
    pub fn nspire_file_move(
        handle: *mut nspire_handle_t,
        src: *const c_char,
        dst: *const c_char,
    ) -> c_int;
    pub fn nspire_file_copy(
        handle: *mut nspire_handle_t,
        src: *const c_char,
        dst: *const c_char,
    ) -> c_int;
    pub fn nspire_file_delete(handle: *mut nspire_handle_t, path: *const c_char) -> c_int;

    pub fn nspire_screenshot(
        handle: *mut nspire_handle_t,
        ptr: *mut *mut nspire_image,
    ) -> c_int;
    pub fn nspire_image_free(ptr: *mut nspire_image);

    pub fn nspire_send_key(handle: *mut nspire_handle_t, code: u32) -> c_int;
    pub fn nspire_echo(
        handle: *mut nspire_handle_t,
        in_data: *const c_void,
        in_len: usize,
        out_data: *mut c_void,
        out_max: usize,
        out_len: *mut usize,
    ) -> c_int;
    pub fn nspire_raw_service(
        handle: *mut nspire_handle_t,
        sid: u16,
        tx: *const c_void,
        tx_len: usize,
        rx: *mut c_void,
        rx_max: usize,
        rx_len: *mut usize,
    ) -> c_int;
}
