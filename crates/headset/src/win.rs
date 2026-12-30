//! Windows HID discovery, overlapped reads/writes, plug/unplug notifications, and SteelSeries GG detection.
use crate::{
    protocol::{self, INTERFACE_TAG, REPORT_LEN, USAGE_PAGE_CMD, USAGE_PAGE_EVENT},
    session::Station,
};
use rustysteel_common::processes;
use std::{
    ffi::c_void,
    io,
    time::{Duration, Instant},
};
use windows::{
    core::{GUID, HSTRING, PCWSTR},
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Register_Notification, CM_Unregister_Notification, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
                SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
                CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0,
                CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HCMNOTIFICATION, SP_DEVICE_INTERFACE_DATA,
                SP_DEVICE_INTERFACE_DETAIL_DATA_W,
            },
            HumanInterfaceDevice::{
                HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_GetProductString, HidP_GetCaps,
                HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
            },
        },
        Foundation::{CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{
            CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            Threading::{
                CreateEventW, OpenProcess, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
            },
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        },
    },
};

const DEFAULT_NAME: &str = "Arctis Nova Pro Wireless";
const WRITE_TIMEOUT_MS: u32 = 1000;

/// Process names of SteelSeries GG and its Engine, which talk to the base station over HID.
const GG_EXES: [&str; 5] = [
    "SteelSeriesGG.exe",
    "SteelSeriesSonar.exe",
    "SteelSeriesGGClient.exe",
    "SteelSeriesEngine.exe",
    "SteelSeriesEngine3.exe",
];

/// PIDs of any running SteelSeries GG / Engine processes.
pub fn gg_pids() -> Vec<u32> {
    let mut found = Vec::new();
    processes::each(|name, pid| {
        if GG_EXES.iter().any(|g| name.eq_ignore_ascii_case(g)) {
            found.push(pid);
        }
        true
    });
    found
}

/// True when SteelSeries GG or Engine is currently running.
pub fn gg_running() -> bool {
    let mut runs = false;
    processes::each(|name, _| {
        if GG_EXES.iter().any(|g| name.eq_ignore_ascii_case(g)) {
            runs = true;
            return false;
        }
        true
    });
    runs
}

/// An owned Win32 HANDLE closed on drop.
pub(crate) struct OwnedHandle(pub HANDLE);

// SAFETY: Win32 event, file and process handles are thread-safe kernel objects.
unsafe impl Send for OwnedHandle {}
// SAFETY: same kernel handle rules as Send.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub fn event(manual_reset: bool) -> io::Result<Self> {
        // SAFETY: creating an unnamed event has no preconditions.
        let h = unsafe { CreateEventW(None, manual_reset, false, None)? };
        Ok(Self(h))
    }

    pub fn set(&self) {
        // SAFETY: `self.0` is a valid event handle owned by `self`.
        let _ = unsafe { SetEvent(self.0) };
    }

    pub fn reset(&self) {
        // SAFETY: `self.0` is a valid event handle owned by `self`.
        let _ = unsafe { ResetEvent(self.0) };
    }

    pub fn open_process_sync(pid: u32) -> Option<Self> {
        // SAFETY: opening a process for PROCESS_SYNCHRONIZE only waits for its exit.
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok().map(Self) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: `self.0` is owned by `self` and closed once here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Paths and metadata for a plugged-in base station (interface 4, collections 0xFFC0 and 0xFF00).
#[derive(Debug, Clone)]
pub struct StationInfo {
    pub name: String,
    pub pid: u16,
    cmd_path: String,
    cmd_in_len: usize,
    cmd_out_len: usize,
    event_path: Option<String>,
    event_in_len: usize,
}

impl StationInfo {
    pub fn command_lengths(&self) -> (usize, usize) {
        (self.cmd_in_len, self.cmd_out_len)
    }
}

#[derive(Debug)]
struct Collection {
    path: String,
    name: String,
    pid: u16,
    usage_page: u16,
    in_len: usize,
    out_len: usize,
}

/// Quick case-insensitive check on the HID device path before opening it for attributes.
/// Filters out unrelated devices and explicitly skips bootloader PID 0x12E1.
fn path_looks_like_station(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if !lower.contains("vid_1038") || !lower.contains(INTERFACE_TAG) || lower.contains("pid_12e1") {
        return false;
    }
    lower.contains("pid_12e0") || lower.contains("pid_12e5") || lower.contains("pid_225d")
}

/// Collections on the same USB interface share the instance prefix before the final `&NNNN`.
fn same_interface(a: &str, b: &str) -> bool {
    fn prefix(p: &str) -> Option<String> {
        let mut parts = p.split('#');
        let _ = parts.next()?;
        let dev = parts.next()?;
        let inst = parts.next()?;
        if !dev.to_ascii_lowercase().contains(INTERFACE_TAG) {
            return None;
        }
        let cut = inst.rfind('&').unwrap_or(inst.len());
        Some(inst[..cut].to_ascii_lowercase())
    }
    matches!((prefix(a), prefix(b)), (Some(x), Some(y)) if x == y)
}

fn hid_guid() -> GUID {
    // SAFETY: HidD_GetHidGuid has no preconditions.
    unsafe { HidD_GetHidGuid() }
}

/// Finds a connected Arctis Nova Pro Wireless base station using metadata-only queries (sends
/// nothing to the device).
pub fn find_station() -> io::Result<Option<StationInfo>> {
    let guid = hid_guid();
    // SAFETY: SetupDiGetClassDevsW returns a handle freed by SetupDiDestroyDeviceInfoList below.
    let dev_info = unsafe { SetupDiGetClassDevsW(Some(&guid), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)? };

    let mut found = Vec::new();
    let mut index = 0u32;
    loop {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `dev_info` is valid and `iface.cbSize` is initialized.
        if unsafe { SetupDiEnumDeviceInterfaces(dev_info, None, &guid, index, &mut iface) }.is_err() {
            break;
        }
        index += 1;

        let mut needed = 0u32;
        // SAFETY: first call queries the required buffer size in bytes.
        let _ = unsafe { SetupDiGetDeviceInterfaceDetailW(dev_info, &iface, None, 0, Some(&mut needed), None) };
        if (needed as usize) < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() {
            continue;
        }

        let words = (needed as usize).div_ceil(size_of::<u32>());
        let mut buf = vec![0u32; words];
        let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: buffer is 4-byte aligned and at least `needed` bytes; `cbSize` is the struct size.
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(dev_info, &iface, Some(detail), needed, None, None).is_err() {
                continue;
            }
            let path_ptr = &raw const (*detail).DevicePath as *const u16;
            let path_words = std::slice::from_raw_parts(
                path_ptr,
                (needed as usize - std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath)) / 2,
            );
            let Some(end) = path_words.iter().position(|&c| c == 0) else { continue };
            let path = String::from_utf16_lossy(&path_words[..end]);
            if !path_looks_like_station(&path) {
                continue;
            }
            if let Some(col) = inspect_collection(&path) {
                found.push(col);
            }
        }
    }
    // SAFETY: `dev_info` was returned by SetupDiGetClassDevsW and is not used again.
    let _ = unsafe { SetupDiDestroyDeviceInfoList(dev_info) };

    let cmd = found
        .iter()
        .find(|c| c.usage_page == USAGE_PAGE_CMD && c.out_len >= REPORT_LEN && c.in_len > 0);
    let Some(cmd) = cmd else {
        return Ok(None);
    };
    let ev = found
        .iter()
        .filter(|c| c.usage_page == USAGE_PAGE_EVENT && c.in_len > 0 && c.pid == cmd.pid)
        .find(|c| same_interface(&c.path, &cmd.path));

    Ok(Some(StationInfo {
        name: cmd.name.clone(),
        pid: cmd.pid,
        cmd_path: cmd.path.clone(),
        cmd_in_len: cmd.in_len,
        cmd_out_len: cmd.out_len,
        event_path: ev.map(|e| e.path.clone()),
        event_in_len: ev.map_or(0, |e| e.in_len),
    }))
}

fn inspect_collection(path: &str) -> Option<Collection> {
    let wide = HSTRING::from(path);
    // Open with desired access 0 (metadata only) so we never interfere with GG or trigger I/O.
    // SAFETY: `wide` is null-terminated; returned handle is wrapped in OwnedHandle.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?
    };
    let handle = OwnedHandle(handle);

    let mut attrs = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: `handle.0` is valid and `attrs.Size` is set.
    if !unsafe { HidD_GetAttributes(handle.0, &mut attrs) } {
        return None;
    }
    if !protocol::is_supported_device(attrs.VendorID, attrs.ProductID) {
        return None;
    }

    let mut preparsed = PHIDP_PREPARSED_DATA::default();
    // SAFETY: `handle.0` is a valid HID handle; `preparsed` is freed before returning.
    if !unsafe { HidD_GetPreparsedData(handle.0, &mut preparsed) } {
        return None;
    }
    let mut caps = HIDP_CAPS::default();
    // SAFETY: `preparsed` came from HidD_GetPreparsedData.
    let status = unsafe { HidP_GetCaps(preparsed, &mut caps) };
    // SAFETY: `preparsed` is freed once here.
    let _ = unsafe { HidD_FreePreparsedData(preparsed) };
    if status != HIDP_STATUS_SUCCESS {
        return None;
    }

    let mut name_buf = [0u16; 128];
    // SAFETY: `name_buf` length in bytes is passed accurately.
    let name = if unsafe { HidD_GetProductString(handle.0, name_buf.as_mut_ptr().cast(), size_of_val(&name_buf) as u32) } {
        let end = name_buf.iter().position(|&c| c == 0).unwrap_or(name_buf.len());
        let s = String::from_utf16_lossy(&name_buf[..end]).trim().to_string();
        if s.is_empty() {
            DEFAULT_NAME.into()
        } else {
            s
        }
    } else {
        DEFAULT_NAME.into()
    };

    Some(Collection {
        path: path.to_string(),
        name,
        pid: attrs.ProductID,
        usage_page: caps.UsagePage,
        in_len: caps.InputReportByteLength as usize,
        out_len: caps.OutputReportByteLength as usize,
    })
}

/// One overlapped HID collection handle with a permanently armed asynchronous read.
pub(crate) struct HidChannel {
    handle: OwnedHandle,
    read_event: OwnedHandle,
    write_event: OwnedHandle,
    read_ov: Box<OVERLAPPED>,
    read_buf: Box<[u8]>,
    read_pending: bool,
    out_len: usize,
}

impl HidChannel {
    pub fn open(path: &str, in_len: usize, out_len: usize, write: bool) -> io::Result<Self> {
        let wide = HSTRING::from(path);
        let access = if write {
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0
        } else {
            FILE_GENERIC_READ.0
        };
        // SAFETY: `wide` is null-terminated; handle is immediately wrapped in OwnedHandle.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )?
        };
        let mut ch = Self {
            handle: OwnedHandle(handle),
            read_event: OwnedHandle::event(true)?,
            write_event: OwnedHandle::event(true)?,
            read_ov: Box::new(OVERLAPPED::default()),
            read_buf: vec![0u8; in_len.max(REPORT_LEN)].into_boxed_slice(),
            read_pending: false,
            out_len,
        };
        ch.arm_read()?;
        Ok(ch)
    }

    pub fn read_event(&self) -> HANDLE {
        self.read_event.0
    }

    fn arm_read(&mut self) -> io::Result<()> {
        if self.read_pending {
            return Ok(());
        }
        self.read_event.reset();
        *self.read_ov = OVERLAPPED {
            hEvent: self.read_event.0,
            ..Default::default()
        };
        // SAFETY: `self.read_buf` and `self.read_ov` are heap-boxed so their addresses stay pinned
        // until `GetOverlappedResult` completes or `Drop` cancels and waits for the I/O.
        let res = unsafe { ReadFile(self.handle.0, Some(&mut self.read_buf), None, Some(&mut *self.read_ov)) };
        match res {
            Ok(()) => {
                // Completed synchronously; ensure the event is signaled so waiters notice.
                self.read_event.set();
                self.read_pending = true;
                Ok(())
            }
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                self.read_pending = true;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Collects the completed overlapped read if ready, and immediately arms the next one.
    pub fn try_take_read(&mut self) -> io::Result<Option<Vec<u8>>> {
        if !self.read_pending {
            self.arm_read()?;
            return Ok(None);
        }
        // SAFETY: the manual-reset event belongs to this read. The other collection may have signalled.
        match unsafe { WaitForSingleObject(self.read_event.0, 0) } {
            WAIT_TIMEOUT => return Ok(None),
            WAIT_OBJECT_0 => {}
            _ => return Err(io::Error::last_os_error()),
        }
        let mut n = 0u32;
        // SAFETY: `read_ov` is the in-flight OVERLAPPED for `self.handle`.
        match unsafe { GetOverlappedResult(self.handle.0, &*self.read_ov, &mut n, false) } {
            Ok(()) => {
                self.read_pending = false;
                let data = self.read_buf[..n as usize].to_vec();
                self.arm_read()?;
                Ok(Some(data))
            }
            Err(e) if e.code() == ERROR_IO_INCOMPLETE.to_hresult() => Ok(None),
            Err(e) => {
                self.read_pending = false;
                Err(e.into())
            }
        }
    }

    /// Writes a 64-byte report (padded to `out_len` if the HID collection expects more) with a
    /// one-second wait before cancellation. The worker keeps the buffers until completion.
    fn write(&mut self, report: &[u8; REPORT_LEN], deadline: Option<Instant>) -> io::Result<()> {
        let mut buf = vec![0u8; self.out_len.max(REPORT_LEN)];
        buf[..REPORT_LEN].copy_from_slice(report);
        self.write_event.reset();
        let mut ov = OVERLAPPED {
            hEvent: self.write_event.0,
            ..Default::default()
        };
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(crate::request_timeout());
        }
        // A PID may have been reused since the cached process list was built.
        if processes::snapshot_matches(|name| GG_EXES.iter().any(|g| name.eq_ignore_ascii_case(g))) != Some(false) {
            return Err(crate::session::gg_error());
        }
        if deadline.is_some_and(|end| Instant::now() + Duration::from_millis(WRITE_TIMEOUT_MS.into()) >= end) {
            return Err(crate::request_timeout());
        }
        // SAFETY: `buf` and `ov` live until the overlapped write finishes or is cancelled below.
        let res = unsafe { WriteFile(self.handle.0, Some(&buf), None, Some(&mut ov)) };
        match res {
            Ok(()) => completed_write(self.handle.0, &ov, buf.len()),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                // SAFETY: `write_event` is a valid event handle.
                let w = unsafe { WaitForSingleObject(self.write_event.0, WRITE_TIMEOUT_MS) };
                if w == WAIT_OBJECT_0 {
                    completed_write(self.handle.0, &ov, buf.len())
                } else {
                    // Cancel before returning so the stack `ov` and `buf` are never touched again.
                    // SAFETY: cancelling and waiting for completion ensures `ov` is no longer in use.
                    unsafe {
                        let _ = CancelIoEx(self.handle.0, Some(&ov));
                        let mut n = 0u32;
                        let _ = GetOverlappedResult(self.handle.0, &ov, &mut n, true);
                    }
                    Err(io::Error::new(io::ErrorKind::TimedOut, "The base station did not accept the command"))
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}

fn completed_write(handle: HANDLE, ov: &OVERLAPPED, expected: usize) -> io::Result<()> {
    let mut n = 0;
    // SAFETY: callers hold the handle and the completed operation until the result is collected.
    unsafe { GetOverlappedResult(handle, ov, &mut n, true)? };
    if n as usize != expected {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "The base station received an incomplete command",
        ));
    }
    Ok(())
}

impl Drop for HidChannel {
    fn drop(&mut self) {
        if self.read_pending {
            // SAFETY: cancel the in-flight read and wait for it to finish before freeing `read_buf`/`read_ov`.
            unsafe {
                let _ = CancelIoEx(self.handle.0, Some(&*self.read_ov));
                let mut n = 0u32;
                let _ = GetOverlappedResult(self.handle.0, &*self.read_ov, &mut n, true);
            }
            self.read_pending = false;
        }
    }
}

/// Real Windows HID base station implementing `Station`.
pub struct HidStation {
    name: String,
    pub(crate) deadline: Option<Instant>,
    cmd: HidChannel,
    events: Option<HidChannel>,
}

impl HidStation {
    pub fn open(info: &StationInfo) -> io::Result<Self> {
        let cmd = HidChannel::open(&info.cmd_path, info.cmd_in_len, info.cmd_out_len, true)?;
        let events = info
            .event_path
            .as_deref()
            .and_then(|p| HidChannel::open(p, info.event_in_len, 0, false).ok());
        Ok(Self {
            deadline: None,
            name: info.name.clone(),
            cmd,
            events,
        })
    }

    pub fn events_open(&self) -> bool {
        self.events.is_some()
    }

    pub(crate) fn read_events(&self) -> Vec<HANDLE> {
        let mut h = vec![self.cmd.read_event()];
        if let Some(ev) = &self.events {
            h.push(ev.read_event());
        }
        h
    }

    pub(crate) fn try_take_any(&mut self) -> io::Result<Option<Vec<u8>>> {
        if let Some(r) = self.cmd.try_take_read()? {
            return Ok(Some(r));
        }
        if let Some(ev) = &mut self.events {
            if let Some(r) = ev.try_take_read()? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
}

fn valid_report(report: &[u8; REPORT_LEN]) -> bool {
    report[0] == protocol::REPORT_CMD
        && report[3..].iter().all(|&b| b == 0)
        && ((report[2] == 0 && protocol::is_allowed(&report[1..2])) || protocol::is_allowed(&report[1..3]))
}

impl Station for HidStation {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn write(&mut self, report: &[u8; REPORT_LEN]) -> io::Result<()> {
        if !valid_report(report) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid base station command"));
        }
        self.cmd.write(report, self.deadline.take())
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        if let Some(r) = self.try_take_any()? {
            return Ok(Some(r));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Ok(None);
            }
            let handles = self.read_events();
            let ms = rem.as_nanos().div_ceil(1_000_000).min(u32::MAX as u128 - 1) as u32;
            // SAFETY: `handles` are valid event handles alive for the duration of the wait.
            let w = unsafe { WaitForMultipleObjects(&handles, false, ms) };
            if w == WAIT_FAILED {
                return Err(io::Error::last_os_error());
            }
            if w == WAIT_TIMEOUT {
                continue;
            }
            if let Some(r) = self.try_take_any()? {
                return Ok(Some(r));
            }
        }
    }
}

/// Registers for Windows HID arrival and removal notifications via `CM_Register_Notification`.
/// Sets `device_event` whenever any HID interface arrives or leaves.
pub(crate) struct DeviceWatcher {
    handle: HCMNOTIFICATION,
    // Kept alive until `CM_Unregister_Notification` finishes in Drop.
    context: *const OwnedHandle,
}

impl DeviceWatcher {
    pub fn register(device_event: std::sync::Arc<OwnedHandle>) -> io::Result<Self> {
        let context = std::sync::Arc::into_raw(device_event);
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: 0,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Reserved: 0,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: hid_guid() },
            },
        };
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the raw Arc owns the event until successful unregistration.
        let cr = unsafe { CM_Register_Notification(&filter, Some(context.cast()), Some(on_device_change), &mut handle) };
        if cr != CR_SUCCESS {
            // SAFETY: registration failed and no callback owns this pointer.
            unsafe { drop(std::sync::Arc::from_raw(context)) };
            return Err(io::Error::other(format!("CM_Register_Notification failed ({})", cr.0)));
        }
        Ok(Self { handle, context })
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `CM_Unregister_Notification` waits for any running callback to finish before returning.
            if unsafe { CM_Unregister_Notification(self.handle) } == CR_SUCCESS {
                // SAFETY: no callback can use the event now. On failure retain its reference.
                unsafe { drop(std::sync::Arc::from_raw(self.context)) };
            }
        }
    }
}

unsafe extern "system" fn on_device_change(
    _hnotify: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _event_data: *const CM_NOTIFY_EVENT_DATA,
    _event_data_size: u32,
) -> u32 {
    if (action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL) && !context.is_null() {
        // SAFETY: the registration owns a strong reference throughout the callback.
        unsafe { &*context.cast::<OwnedHandle>() }.set();
    }
    0
}

/// Waits on `handles` for up to `timeout` (`None` = `INFINITE`). Returns the signaled index or `None` on timeout.
pub(crate) fn wait_any(handles: &[HANDLE], timeout: Option<Duration>) -> Option<usize> {
    let ms = match timeout {
        None => INFINITE,
        Some(d) => d.as_millis().min((INFINITE - 1) as u128) as u32,
    };
    // SAFETY: all handles in `handles` are valid for the duration of the wait.
    let w = unsafe { WaitForMultipleObjects(handles, false, ms) };
    let idx = w.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    (idx < handles.len()).then_some(idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_read_survives_poll_and_is_cancelled_on_drop() {
        pipe_reads(false);
        pipe_reads(true);
    }

    fn pipe_reads(disconnect: bool) {
        use windows::Win32::{
            Storage::FileSystem::PIPE_ACCESS_DUPLEX,
            System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
        };
        let path = format!(r"\\.\pipe\rustysteel-headset-test-{}", std::process::id());
        let wide = HSTRING::from(&path);
        // SAFETY: the name is null-terminated and the server handle is owned until the test ends.
        let server = OwnedHandle(unsafe { CreateNamedPipeW(&wide, PIPE_ACCESS_DUPLEX, PIPE_REJECT_REMOTE_CLIENTS, 1, 256, 256, 0, None) });
        assert!(!server.0.is_invalid());
        let mut channel = HidChannel::open(&path, 64, 64, true).unwrap();
        assert!(channel.try_take_read().unwrap().is_none());
        assert!(channel.read_pending);
        let report = protocol::build_report(&[protocol::OP_HOME_SCREEN, 1]).unwrap();
        let err = channel.write(&report, Some(Instant::now())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        let mut count = 0;
        // SAFETY: synchronous server write, with the data and count alive until return.
        unsafe { WriteFile(server.0, Some(&[6, 16]), Some(&mut count), None) }.unwrap();
        assert_eq!(wait_any(&[channel.read_event()], Some(Duration::from_secs(1))), Some(0));
        assert_eq!(channel.try_take_read().unwrap().unwrap(), [6, 16]);
        assert!(channel.read_pending);
        let mut replies = [0; 128];
        replies[1] = 0x80;
        replies[65] = 0xb0;
        // SAFETY: synchronous server write into the pipe with room for both full reports.
        unsafe { WriteFile(server.0, Some(&replies), Some(&mut count), None) }.unwrap();
        assert_eq!(count, 128);
        for opcode in [0x80, 0xb0] {
            assert_eq!(wait_any(&[channel.read_event()], Some(Duration::from_secs(1))), Some(0));
            assert_eq!(channel.try_take_read().unwrap().unwrap()[1], opcode);
        }
        assert!(channel.try_take_read().unwrap().is_none());
        if disconnect {
            drop(server);
            assert_eq!(wait_any(&[channel.read_event()], Some(Duration::from_secs(1))), Some(0));
            assert!(channel.try_take_read().is_err());
            assert!(!channel.read_pending);
        } else {
            assert!(channel.read_pending);
            drop(channel);
        }
    }

    #[test]
    fn fresh_snapshot_finds_this_process() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        assert_eq!(processes::snapshot_matches(|n| n.eq_ignore_ascii_case(name)), Some(true));
    }

    #[test]
    fn raw_reports_cannot_bypass_the_command_list() {
        let mut report = protocol::build_report(&[protocol::QUERY_STATUS]).unwrap();
        assert!(valid_report(&report));
        report[63] = 1;
        assert!(!valid_report(&report));
        report[63] = 0;
        report[1] = protocol::OP_MIC_LIGHT;
        assert!(!valid_report(&report));
        report[2] = 1;
        assert!(valid_report(&report));
        report[1] = 0xff;
        assert!(!valid_report(&report));
    }

    #[test]
    fn path_filter_accepts_known_pids_and_rejects_bootloader() {
        assert!(path_looks_like_station(r"\\?\hid#vid_1038&pid_12e0&mi_04&col01#8&1234&0&0000#{4d1e55b2}"));
        assert!(path_looks_like_station(r"\\?\HID#VID_1038&PID_12E5&MI_04&COL02#8&1234&0&0001#{4d1e55b2}"));
        assert!(path_looks_like_station(r"\\?\hid#vid_1038&pid_225d&mi_04&col01#8&1234&0&0000#{4d1e55b2}"));
        assert!(!path_looks_like_station(
            r"\\?\hid#vid_1038&pid_12e1&mi_04&col01#8&1234&0&0000#{4d1e55b2}"
        ));
        assert!(!path_looks_like_station(
            r"\\?\hid#vid_1038&pid_12e0&mi_03&col01#8&1234&0&0000#{4d1e55b2}"
        ));
    }

    #[test]
    fn same_interface_pairs_collections_of_one_station() {
        let a = r"\\?\hid#vid_1038&pid_12e0&mi_04&col01#a&2ee5fa32&0&0000#{4d1e55b2}";
        let b = r"\\?\hid#vid_1038&pid_12e0&mi_04&col02#a&2ee5fa32&0&0001#{4d1e55b2}";
        let c = r"\\?\hid#vid_1038&pid_12e0&mi_04&col02#a&99999999&0&0001#{4d1e55b2}";
        assert!(same_interface(a, b));
        assert!(!same_interface(a, c));
    }
}
