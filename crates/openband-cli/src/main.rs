mod output;
mod transport;

use openband_ama::{AmaAction, AmaSession, AudioFormat, SessionState};
use openband_audio::{OpusDecoder, Upsampler16To48};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static RUNNING: AtomicBool = AtomicBool::new(true);

#[cfg(unix)]
extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

#[cfg(unix)]
extern "C" fn handle_signal(_sig: i32) {
    RUNNING.store(false, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicMode {
    /// Only open the headphone mic stream when an OS app is actively recording from OpenBand Stereo Mic.
    Auto,
    /// Keep the headphone mic stream continuously open while connected (one chime on connect, zero dips after).
    Warm,
}

fn print_usage() {
    println!(
        "OpenBand — Use your Bluetooth headphones' built-in mic without losing stereo audio\n\
         \n\
         USAGE:\n\
         \topenband scan\n\
         \topenband set-default-input\n\
         \topenband run [--mode auto|warm] [--device <name-or-address>] [--no-override] [--no-auto-input]\n\
         \n\
         MODES:\n\
         \twarm (default)  Keep headphone mic stream warm continuously (1 startup chime, zero cutouts when recording)\n\
         \tauto            Activate headphone mic only while an app records (saves battery, brief chime on start)\n"
    );
}

fn main() {
    #[cfg(unix)]
    unsafe {
        signal(2 /* SIGINT */, handle_signal);
        signal(15 /* SIGTERM */, handle_signal);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_usage();
        return;
    }

    match args[0].as_str() {
        "scan" => cmd_scan(),
        "set-default-input" => match output::open_sink().and_then(|mut s| s.select_as_default_input()) {
            Ok(()) => println!("Default input device set to OpenBand Stereo Mic."),
            Err(e) => {
                eprintln!("[openband] ERROR: {e}");
                std::process::exit(1);
            }
        },
        "run" => {
            let mut mode = MicMode::Warm;
            let mut device_filter: Option<String> = None;
            let mut auto_override = true;
            let mut auto_default_input = true;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--mode" if i + 1 < args.len() => {
                        mode = match args[i + 1].as_str() {
                            "warm" => MicMode::Warm,
                            "auto" => MicMode::Auto,
                            other => {
                                eprintln!("Unknown mode `{other}` (use `auto` or `warm`)");
                                std::process::exit(1);
                            }
                        };
                        i += 2;
                    }
                    "--device" if i + 1 < args.len() => {
                        device_filter = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--no-override" => {
                        auto_override = false;
                        i += 1;
                    }
                    "--no-auto-input" => {
                        auto_default_input = false;
                        i += 1;
                    }
                    other => {
                        eprintln!("Unknown option: {other}");
                        print_usage();
                        std::process::exit(1);
                    }
                }
            }

            if let Err(e) = cmd_run(mode, device_filter, auto_override, auto_default_input) {
                eprintln!("[openband] ERROR: {e}");
                std::process::exit(1);
            }
        }
        other => {
            eprintln!("Unknown command `{other}`");
            print_usage();
            std::process::exit(1);
        }
    }
}

fn cmd_scan() {
    match transport::scan_ama_devices() {
        Ok(devs) if devs.is_empty() => {
            println!("No connected Bluetooth headphones advertising the AMA mic service found.");
            println!("Make sure your headphones are connected via Bluetooth and support Alexa/AMA.");
        }
        Ok(devs) => {
            println!("Compatible AMA Bluetooth headphones ({}):", devs.len());
            for d in devs {
                println!("  - {} [{}] (RFCOMM channel {})", d.name, d.address, d.rfcomm_channel);
            }
        }
        Err(e) => {
            eprintln!("Scan failed: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_run(
    mode: MicMode,
    device_filter: Option<String>,
    auto_override: bool,
    auto_default_input: bool,
) -> Result<(), String> {
    let mut sink = output::open_sink()?;
    let mut opus = OpusDecoder::new(16000, 1)?;
    let mut upsampler = Upsampler16To48::new();
    let mut pcm16_buf = [0i16; 960];
    let mut f32_48k_buf: Vec<f32> = Vec::with_capacity(4096);

    println!("STATUS:SEARCHING");

    while RUNNING.load(Ordering::SeqCst) {
        let devices = match transport::scan_ama_devices() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("[openband] scan error: {e}");
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };

        let target = devices.into_iter().find(|d| match &device_filter {
            None => true,
            Some(f) => {
                let fl = f.to_lowercase();
                d.name.to_lowercase().contains(&fl) || d.address.to_lowercase().contains(&fl)
            }
        });

        let Some(dev) = target else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };

        println!(
            "STATUS:CONNECTING:{}:{}",
            dev.name, dev.address
        );

        let mut rfcomm = match transport::connect(&dev) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[openband] connect error: {e}");
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };

        let mut session = AmaSession::new(auto_override);
        let mut active_format = AudioFormat::Opus16kHz32kbpsCbr20ms;
        let mut last_voice_rx = Instant::now();
        let mut streaming_desired = false;
        let mut idle_since: Option<Instant> = None;

        // Kick off AMA v1 handshake
        for act in session.start_handshake() {
            if let AmaAction::SendBytes(b) = act {
                let _ = rfcomm.write(&b);
            }
        }

        while RUNNING.load(Ordering::SeqCst) && !rfcomm.is_closed() {
            // Check whether mic streaming should be active right now.
            let should_stream = match mode {
                MicMode::Warm => true,
                MicMode::Auto => match sink.has_active_clients() {
                    Some(true) => {
                        idle_since = None;
                        true
                    }
                    Some(false) => {
                        // Brief 3-second grace window so quick app restarts don't re-trigger chime.
                        let since = *idle_since.get_or_insert_with(Instant::now);
                        streaming_desired && since.elapsed() < Duration::from_secs(3)
                    }
                    None => true, // OS sink can't detect clients -> behave like warm mode.
                },
            };

            if session.state() == SessionState::Ready && should_stream && !streaming_desired {
                streaming_desired = true;
                upsampler.reset();
                sink.clear();
                last_voice_rx = Instant::now();
                for act in session.start_speech() {
                    if let AmaAction::SendBytes(b) = act {
                        let _ = rfcomm.write(&b);
                    }
                }
            } else if streaming_desired && !should_stream {
                streaming_desired = false;
                for act in session.stop_speech() {
                    if let AmaAction::SendBytes(b) = act {
                        let _ = rfcomm.write(&b);
                    }
                }
                sink.clear();
                println!("STATUS:STANDBY:{}", dev.name);
            }

            // Watchdog: if we're supposed to be streaming and no voice arrived for >3s, re-request speech.
            if session.state() == SessionState::Streaming
                && streaming_desired
                && last_voice_rx.elapsed() > Duration::from_secs(3)
            {
                eprintln!("[openband] voice stream stalled; re-requesting speech...");
                for act in session.stop_speech() {
                    if let AmaAction::SendBytes(b) = act {
                        let _ = rfcomm.write(&b);
                    }
                }
                last_voice_rx = Instant::now();
                for act in session.start_speech() {
                    if let AmaAction::SendBytes(b) = act {
                        let _ = rfcomm.write(&b);
                    }
                }
            }

            let rx = match rfcomm.poll_read(20) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("[openband] rfcomm read error: {e}");
                    break;
                }
            };

            if rx.is_empty() {
                continue;
            }

            for act in session.on_bytes(&rx) {
                match act {
                    AmaAction::SendBytes(b) => {
                        if let Err(e) = rfcomm.write(&b) {
                            eprintln!("[openband] rfcomm write error: {e}");
                        }
                    }
                    AmaAction::DeviceIdentified(info) => {
                        let batt = info
                            .battery_level
                            .map(|b| format!("{b}%"))
                            .unwrap_or_else(|| "?".into());
                        println!("INFO:DEVICE:{}:battery={batt}", info.name);
                    }
                    AmaAction::Ready => {
                        if auto_default_input {
                            if let Err(e) = sink.select_as_default_input() {
                                eprintln!("[openband] auto-select default input failed: {e}");
                            }
                        }
                        println!("STATUS:STANDBY:{}", dev.name);
                    }
                    AmaAction::SpeechStarted { format, dialog_id } => {
                        active_format = format;
                        last_voice_rx = Instant::now();
                        println!(
                            "STATUS:STREAMING:{}:format={format:?}:dialog=0x{dialog_id:08x}",
                            dev.name
                        );
                    }
                    AmaAction::SpeechStopped(err) => {
                        if let Some(e) = err {
                            eprintln!("[openband] speech stopped with error: {e:?}");
                        }
                        println!("STATUS:STANDBY:{}", dev.name);
                    }
                    AmaAction::VoiceData(payload) => {
                        last_voice_rx = Instant::now();
                        f32_48k_buf.clear();

                        if let Some(frame_bytes) = active_format.opus_frame_bytes() {
                            let mut off = 0;
                            while off + frame_bytes <= payload.len() {
                                if let Ok(n) =
                                    opus.decode_frame(&payload[off..off + frame_bytes], &mut pcm16_buf)
                                {
                                    upsampler.process_i16(&pcm16_buf[..n], &mut f32_48k_buf);
                                }
                                off += frame_bytes;
                            }
                        } else if active_format == AudioFormat::PcmL16_16kHzMono {
                            let samples: Vec<i16> = payload
                                .chunks_exact(2)
                                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            upsampler.process_i16(&samples, &mut f32_48k_buf);
                        }

                        if !f32_48k_buf.is_empty() {
                            let _ = sink.push_f32_48k(&f32_48k_buf);
                        }
                    }
                }
            }
        }

        // Clean shutdown of speech stream before closing RFCOMM.
        for act in session.stop_speech() {
            if let AmaAction::SendBytes(b) = act {
                let _ = rfcomm.write(&b);
            }
        }
        let _ = rfcomm.poll_read(150);
        sink.clear();
        if auto_default_input {
            sink.restore_default_input();
        }

        if RUNNING.load(Ordering::SeqCst) {
            println!("STATUS:SEARCHING");
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    println!("STATUS:STOPPED");
    Ok(())
}
