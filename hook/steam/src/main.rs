//! `kit-hook-steam <stage> --request <request.json>`: the Steam Hook's
//! exporter, run by Kit's Hook Manager. Prints one JSON event per line.
//! End of standard input means cancel: stop SteamCMD and exit.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kit_hook_sdk::protocol::{Event, Request, Stage};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stage = args.first().and_then(|s| Stage::parse(s));
    let request = args.iter().position(|a| a == "--request").and_then(|i| args.get(i + 1));
    let (Some(stage), Some(request)) = (stage, request) else {
        eprintln!("usage: kit-hook-steam <validate|package|preview|upload|sign-in|sign-out> --request <request.json>");
        std::process::exit(2);
    };
    let request = match Request::load(std::path::Path::new(request)) {
        Ok(r) => r,
        Err(e) => {
            Event::Result { ok: false, message: "Kit's request couldn't be read.".into(), details: e, platform_build: None, url: None }.emit();
            std::process::exit(1);
        }
    };
    // Kit closes our stdin to cancel (and when it closes).
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut sink = [0u8; 64];
            let mut stdin = std::io::stdin();
            while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
            cancel.store(true, Ordering::SeqCst);
        });
    }
    kit_hook_steam::run(stage, &request, &cancel, &mut |e: Event| e.emit());
}
