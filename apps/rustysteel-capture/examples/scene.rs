//! A moving test picture to record: `scene <width> <height> <frames per second, 0 for as many as possible> <seconds> [behind] [sound] [wobble]`.
//! With `sound` it also plays a noise that nobody can hear, with a peak at each full second of the picture.
//! With `wobble` the window loses its last line and gets it back a few times a second, as some games do.
//! The number of each frame is written into the picture as a row of black and white blocks, so a clip shows what was left out.
#[path = "../src/clock.rs"]
mod clock;
mod faint;

use clock::SECOND;
use std::{
    ffi::c_void,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use windows::{
    core::{s, w, Result},
    Win32::{
        Foundation::*,
        Graphics::{Direct3D::Fxc::D3DCompile, Direct3D::*, Direct3D11::*, Dxgi::Common::*, Dxgi::*},
        Media::timeBeginPeriod,
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::*,
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            HiDpi::*,
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::*,
        },
    },
};

const SHADER: &str = r"
cbuffer C : register(b0) { uint n; float t; float2 size; };
float4 vs(uint i : SV_VertexID) : SV_Position { return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1); }
float hash(float2 p) { return frac(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }
float noise(float2 p) { float2 i = floor(p), f = frac(p); f = f * f * (3 - 2 * f);
  return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y); }
float4 ps(float4 at : SV_Position) : SV_Target {
  float2 uv = at.xy / size;
  if (uv.y < 0.05) { uint bit = (uint)(uv.x * 16); return ((n >> bit) & 1) ? 1 : 0; }
  float2 p = at.xy * 1080 / size.y + float2(t * 700, sin(t * 2) * 200);
  float a = noise(p / 90) * 0.5 + noise(p / 23) * 0.3 + noise(p / 5) * 0.2;
  float edge = step(0.55, noise(p / 160));
  return float4(lerp(float3(0.25, 0.33, 0.3), float3(0.75, 0.55, 0.4), edge) * (0.5 + a), 1);
}";

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: only passes the message on.
    unsafe { DefWindowProcW(h, m, w, l) }
}

unsafe fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<Vec<u8>> {
    let mut b = None;
    D3DCompile(SHADER.as_ptr().cast(), SHADER.len(), None, None, None, entry, target, 0, 0, &mut b, None)?;
    let b = b.unwrap();
    Ok(std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec())
}

/// Whether the screens are on. Asking does not wake them.
fn awake() -> bool {
    static STATE: AtomicU32 = AtomicU32::new(1);
    unsafe extern "system" fn hear(_: *const c_void, _: u32, setting: *const c_void) -> u32 {
        // SAFETY: Windows gives a setting with one number for this event.
        STATE.store((*setting.cast::<POWERBROADCAST_SETTING>()).Data[0] as u32, Relaxed);
        0
    }
    let to = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(hear),
        Context: std::ptr::null_mut(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: the callback is a function, and the parameters live through the call. Windows tells the present state at once.
    let r = unsafe {
        PowerSettingRegisterNotification(
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_CALLBACK,
            HANDLE((&raw const to).cast_mut().cast()),
            &mut handle,
        )
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    r.is_ok() && STATE.load(Relaxed) != 0
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| a[i].parse::<u32>().expect("a number");
    let (width, height, fps, seconds) = (number(0), number(1), number(2), number(3));
    if !awake() {
        println!("the screens are asleep, so there is nothing to record");
        std::process::exit(2);
    }
    let behind = a.iter().any(|a| a == "behind");
    // SAFETY: plain window and Direct3D calls on this thread, with objects that live to the end.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        timeBeginPeriod(1);
        // Windows shows, and records, nothing while the screen sleeps.
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: w!("RustySteelScene"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            if behind { WS_EX_NOACTIVATE | WS_EX_APPWINDOW } else { WS_EX_APPWINDOW },
            class.lpszClassName,
            w!("RustySteel test scene"),
            WS_POPUP,
            0,
            0,
            width as i32,
            height as i32,
            None,
            None,
            Some(class.hInstance),
            None,
        )?;
        let place = if behind { HWND_BOTTOM } else { HWND_TOP };
        SetWindowPos(window, Some(place), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
        if !behind {
            // Windows only lets the program in front hand over the front, so this joins it for a moment.
            let (now, me) = (GetWindowThreadProcessId(GetForegroundWindow(), None), GetCurrentThreadId());
            let _ = AttachThreadInput(now, me, true);
            let _ = SetForegroundWindow(window);
            let _ = AttachThreadInput(now, me, false);
            let front = GetForegroundWindow() == window;
            println!("in front: {front}");
        }
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            OutputWindow: window,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
        };
        let (mut chain, mut dev, mut ctx) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            Default::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut chain),
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (chain, dev, ctx): (IDXGISwapChain, ID3D11Device, ID3D11DeviceContext) = (chain.unwrap(), dev.unwrap(), ctx.unwrap());
        let (mut vs, mut ps, mut cb) = (None, None, None);
        dev.CreateVertexShader(&compile(s!("vs"), s!("vs_5_0"))?, None, Some(&mut vs))?;
        dev.CreatePixelShader(&compile(s!("ps"), s!("ps_5_0"))?, None, Some(&mut ps))?;
        let bd = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        dev.CreateBuffer(&bd, None, Some(&mut cb))?;
        let start = clock::now();
        if a.iter().any(|a| a == "sound") {
            std::thread::spawn(move || faint::play(start));
        }
        let (mut lines, mut seed) = (height as i32, 1u32);
        let wobble = a.iter().any(|a| a == "wobble");
        let mut touched = 0;
        let mut n = 0u32;
        let mut m = MSG::default();
        while clock::now() - start < seconds as i64 * SECOND {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            // In front it is in the way of whoever comes back to the PC.
            let mut input = LASTINPUTINFO {
                cbSize: size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            let _ = GetLastInputInfo(&mut input);
            if n < 30 {
                touched = input.dwTime;
            } else if !behind && input.dwTime != touched {
                println!("somebody is back");
                break;
            }
            if fps > 0 {
                let due = start + n as i64 * SECOND / fps as i64;
                while clock::now() < due {
                    if due - clock::now() > 20_000 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    } else {
                        std::hint::spin_loop();
                    }
                }
            }
            if wobble {
                let mut bounds = RECT::default();
                GetClientRect(window, &mut bounds)?;
                // The picture follows the window a few frames later, as in a game.
                if n.is_multiple_of(5) && bounds.bottom != lines {
                    lines = bounds.bottom;
                    chain.ResizeBuffers(0, 0, 0, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0))?;
                }
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if seed >> 24 < 24 {
                    let line = (bounds.bottom == height as i32) as i32;
                    SetWindowPos(
                        window,
                        None,
                        0,
                        0,
                        width as i32,
                        height as i32 - line,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )?;
                }
            }
            let t = (clock::now() - start) as f32 / SECOND as f32;
            let c = [n, t.to_bits(), (width as f32).to_bits(), (height as f32).to_bits()];
            ctx.UpdateSubresource(cb.as_ref().unwrap(), 0, None, c.as_ptr().cast(), 0, 0);
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut view = None;
            dev.CreateRenderTargetView(&back, None, Some(&mut view))?;
            ctx.OMSetRenderTargets(Some(&[view]), None);
            let port = D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            };
            ctx.RSSetViewports(Some(&[port]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(vs.as_ref(), None);
            ctx.PSSetShader(ps.as_ref(), None);
            ctx.PSSetConstantBuffers(0, Some(&[cb.clone()]));
            ctx.Draw(3, 0);
            chain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
            n += 1;
        }
        println!("{n} frames in {seconds} s");

        DestroyWindow(window)
    }
}
