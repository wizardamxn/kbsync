//! Cosmic Byte Phantom TKL (wired, 258A:010C) lighting over HID feature report 6.
//! Protocol taken from Cosmic Byte Orbit's PhantomDriver.js / bytech-sdk.js:
//!   every command is a 519-byte payload behind report id 6 (520 bytes on the wire)
//!   0x08 [8,0,0,1,0,122,1, (R,G,B)*126]              live frame, interleaved (hardware-tested: no blink)
//!   0x06 [6,0,0,1,0,122,1, R[126], G[126], B[126]]   stored custom colours — saved to flash, blinks
//!   0x84 [132,0,0,1,0,128]                           read config table (reply via GetFeature)
//!   0x04 [4,0,0,1,0,128,0, table[512]]               write config table (mode = table[9..11], BE)
//! LED slot = column * 6 + row (row 0 = top), 16 columns used.

use std::{ffi::c_void, mem::size_of, thread::sleep, time::Duration};
use windows::{
    core::PCWSTR,
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*},
        Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND},
        Storage::FileSystem::*,
    },
};

const VID: u16 = 0x258A;
const PID: u16 = 0x010C;
const REPORT_LEN: usize = 520;
pub const SLOTS: usize = 126;
pub const CUSTOM_MODE: u16 = 277;

pub type Profile = [u8; 512];

pub struct Kb {
    h: HANDLE,
}

impl Drop for Kb {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

unsafe fn is_light_iface(h: HANDLE) -> bool {
    let mut a = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    if !HidD_GetAttributes(h, &mut a).as_bool() || a.VendorID != VID || a.ProductID != PID {
        return false;
    }
    let mut pp = PHIDP_PREPARSED_DATA::default();
    if !HidD_GetPreparsedData(h, &mut pp).as_bool() {
        return false;
    }
    let mut caps = HIDP_CAPS::default();
    let ok = HidP_GetCaps(pp, &mut caps).is_ok();
    let _ = HidD_FreePreparsedData(pp);
    ok && caps.UsagePage == 0xFF00 && caps.FeatureReportByteLength as usize == REPORT_LEN
}

impl Kb {
    pub fn open() -> Option<Kb> {
        unsafe {
            let guid = HidD_GetHidGuid();
            let set = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), HWND::default(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?;
            let mut found = None;
            let mut i = 0;
            loop {
                let mut d = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
                if SetupDiEnumDeviceInterfaces(set, None, &guid, i, &mut d).is_err() {
                    break;
                }
                i += 1;
                let mut req = 0u32;
                let _ = SetupDiGetDeviceInterfaceDetailW(set, &d, None, 0, Some(&mut req), None);
                if req == 0 {
                    continue;
                }
                let mut buf = vec![0u64; (req as usize + 7) / 8];
                let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*det).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(set, &d, Some(det), req, None, None).is_err() {
                    continue;
                }
                let path = PCWSTR((*det).DevicePath.as_ptr());
                let Ok(h) = CreateFileW(
                    path,
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    HANDLE::default(),
                ) else {
                    continue;
                };
                if is_light_iface(h) {
                    found = Some(Kb { h });
                    break;
                }
                let _ = CloseHandle(h);
            }
            let _ = SetupDiDestroyDeviceInfoList(set);
            found
        }
    }

    fn send(&self, payload: &[u8]) -> bool {
        let mut b = [0u8; REPORT_LEN];
        b[0] = 6;
        b[1..1 + payload.len()].copy_from_slice(payload);
        unsafe { HidD_SetFeature(self.h, b.as_ptr() as *const c_void, REPORT_LEN as u32).as_bool() }
    }

    pub fn read_profile(&self) -> Option<Profile> {
        for _ in 0..3 {
            if self.send(&[132, 0, 0, 1, 0, 128]) {
                sleep(Duration::from_millis(30));
                let mut b = [0u8; REPORT_LEN];
                b[0] = 6;
                let ok = unsafe { HidD_GetFeature(self.h, b.as_mut_ptr() as *mut c_void, REPORT_LEN as u32).as_bool() };
                if ok && b[1] == 132 {
                    let mut p = [0u8; 512];
                    p.copy_from_slice(&b[8..520]);
                    return Some(p);
                }
            }
            sleep(Duration::from_millis(100));
        }
        None
    }

    pub fn write_profile(&self, p: &Profile) -> bool {
        let mut f = [0u8; 519];
        f[..7].copy_from_slice(&[4, 0, 0, 1, 0, 128, 0]);
        f[7..].copy_from_slice(p);
        self.send(&f)
    }

    /// Blank the stored custom colours (opcode 6 = a flash write; call rarely, never per frame).
    pub fn store_colors_black(&self) -> bool {
        let mut f = [0u8; 7 + 3 * SLOTS];
        f[..7].copy_from_slice(&[6, 0, 0, 1, 0, 122, 1]);
        self.send(&f)
    }

    /// Live frame (opcode 8): interleaved [r,g,b] per slot. Shown immediately, not stored,
    /// no blink. (Opcode 6 is the stored custom buffer: it is saved to flash on every write
    /// and blinks the LEDs, so it must never be used for streaming.)
    pub fn live(&self, rgb: &[[u8; 3]; SLOTS]) -> bool {
        let mut f = [0u8; 7 + 3 * SLOTS];
        f[..7].copy_from_slice(&[8, 0, 0, 1, 0, 122, 1]);
        for (i, c) in rgb.iter().enumerate() {
            f[7 + 3 * i..10 + 3 * i].copy_from_slice(c);
        }
        self.send(&f)
    }
}

pub fn mode_of(p: &Profile) -> u16 {
    (p[9] as u16) << 8 | p[10] as u16
}

pub fn set_mode(p: &mut Profile, mode: u16) {
    p[9] = (mode >> 8) as u8;
    p[10] = mode as u8;
}
