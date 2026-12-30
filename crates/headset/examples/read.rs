//! Diagnostic reader for the SteelSeries Arctis Nova Pro Wireless base station.
//! Sends ONLY the three read-only queries (0x10 firmware, 0x80 screen, 0xB0 status),
//! prints raw reply bytes in hex alongside the parsed fields, and never writes a setting.
use rustysteel_headset::{
    protocol::{
        self, build_report, hex, parse_firmware, parse_screen, parse_status, COMMAND_GAP, QUERY_FIRMWARE, QUERY_SCREEN, QUERY_STATUS, REPORT_CMD,
    },
    session::Station,
    win::{self, HidStation},
};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_millis(600);

fn query_once(station: &mut HidStation, opcode: u8) -> std::io::Result<Option<Vec<u8>>> {
    let report = build_report(&[opcode]).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    station.write(&report)?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Ok(None);
        }
        let Some(r) = station.read(rem)? else {
            return Ok(None);
        };
        if r.len() >= 2 && r[0] == REPORT_CMD && r[1] == opcode {
            return Ok(Some(r));
        }
    }
}

fn query(station: &mut HidStation, opcode: u8) -> Option<Vec<u8>> {
    match query_once(station, opcode) {
        Ok(Some(reply)) => return Some(reply),
        Ok(None) => println!("Raw 0x{opcode:02X}: no reply within {} ms", TIMEOUT.as_millis()),
        Err(e) => {
            if let Some(code) = e.raw_os_error() {
                // windows-rs may wrap a Win32 error in an HRESULT.
                let number = if code as u32 >> 16 == 0x8007 { code & 0xffff } else { code };
                println!("Raw 0x{opcode:02X}: error {number}: {e}");
            } else {
                println!("Raw 0x{opcode:02X}: {:?}: {e}", e.kind());
            }
        }
    }
    None
}

fn main() {
    if win::gg_running() {
        println!("SteelSeries GG or Engine is running. Nothing was sent to the base station.");
        return;
    }

    let info = match win::find_station() {
        Ok(Some(info)) => info,
        Ok(None) => {
            println!("No Arctis Nova Pro Wireless base station found.");
            return;
        }
        Err(e) => {
            eprintln!("Could not search for HID devices: {e}");
            std::process::exit(1);
        }
    };

    println!("Name:     {}", info.name);
    println!("PID:      0x{:04X}", info.pid);

    let (input, output) = info.command_lengths();
    println!(
        "Command collection: usage page 0x{:04X}, input {input} bytes, output {output} bytes",
        protocol::USAGE_PAGE_CMD
    );
    let mut station = match HidStation::open(&info) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Could not open base station: {e}");
            std::process::exit(1);
        }
    };

    println!("Event collection opened: {}", station.events_open());
    let fw_raw = query(&mut station, QUERY_FIRMWARE);
    std::thread::sleep(COMMAND_GAP);
    let screen_raw = query(&mut station, QUERY_SCREEN);
    std::thread::sleep(COMMAND_GAP);
    let status_raw = query(&mut station, QUERY_STATUS);

    println!();
    if let Some(r) = &fw_raw {
        println!("Firmware: {}", parse_firmware(r).unwrap_or_else(|| "none".into()));
        println!("Raw 0x10: {}", hex(r));
    }

    println!();
    let mut values = rustysteel_common::ipc::HeadsetValues::default();
    let mut unfamiliar = false;

    if let Some(r) = &screen_raw {
        println!("Raw 0x80: {}", hex(r));
        match parse_screen(r) {
            Ok(sc) => protocol::apply_screen(&mut values, sc),
            Err(why) => {
                unfamiliar = true;
                println!("Screen parse warning: {why}");
            }
        }
    }

    println!();
    if let Some(r) = &status_raw {
        println!("Raw 0xB0: {}", hex(r));
        match parse_status(r) {
            Ok(st) => {
                println!("Link:     {:?}", st.link);
                println!("Battery:  {}", st.battery.map_or_else(|| "unknown".into(), |b| format!("{b}%")));
                println!("Spare:    {}", st.spare.map_or_else(|| "none".into(), |b| format!("{b}%")));
                protocol::apply_status(&mut values, &st);
            }
            Err(why) => {
                unfamiliar = true;
                println!("Status parse warning: {why}");
            }
        }
    }

    println!();
    println!("Values:");
    println!("  auto_off:           {:?}", values.auto_off);
    println!("  mic_light:          {:?}", values.mic_light);
    println!("  bluetooth_at_start: {:?}", values.bluetooth_at_start);
    println!("  call_sound:         {:?}", values.call_sound);
    println!("  screen_brightness:  {:?}", values.screen_brightness);
    println!("  screen_dim:         {:?}", values.screen_dim);
    println!("  home_screen:        {:?}", values.home_screen);
    println!("  wireless_mode:      {:?}", values.wireless_mode);
    if unfamiliar {
        println!();
        println!("Note: at least one reply looked unfamiliar; RustySteel would keep this device read-only.");
    }
}
