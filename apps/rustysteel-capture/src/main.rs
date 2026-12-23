//! Capture process. For now it only proves the process model: it lives and dies with the main process.
#![windows_subsystem = "windows"]
use rustysteel_common::{
    data_dir,
    ipc::{connect, pipe_name, Request, Response, Role},
    log, logging,
};
use std::{process::ExitCode, time::Duration};

fn main() -> ExitCode {
    let _ = logging::init(&data_dir(), "capture");
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log!("stopped: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> std::io::Result<()> {
    let mut main = connect(&pipe_name(), Duration::from_secs(5))?;
    main.ask(&Request::Hello {
        role: Role::Capture,
        pid: std::process::id(),
    })?;
    log!("connected");
    while main.ask(&Request::Poll)? != Response::Stop {
        std::thread::sleep(Duration::from_millis(250));
    }
    log!("told to stop");
    Ok(())
}
