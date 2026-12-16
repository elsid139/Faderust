#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use faderust_core::{audio, cable, Host};

struct BackgroundHost;

impl Host for BackgroundHost {
    fn state(&self, _: audio::UiState) {}
    fn notice(&self, _: audio::Notice) {}
    fn visible(&self) -> bool {
        false
    }
}

fn main() {
    let Some(directory) = std::env::args_os().nth(1) else {
        std::process::exit(2);
    };
    let _core = faderust_core::start_soundlane(Arc::new(BackgroundHost), Path::new(&directory));
    // The desktop keeps the write end. EOF also handles a terminated desktop process.
    let _ = std::io::stdin().read(&mut [0u8]);
    cable::stop();
    faderust_core::apps::capture::clean_exit();
}
