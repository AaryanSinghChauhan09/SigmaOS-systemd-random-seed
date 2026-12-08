//! SigmaOS-systemd-random-seed — random seed CLI.
//!
//! Commands:
//!   status          inspect seed file
//!   boot            credit seed to kernel RNG (RNDADDENTROPY)
//!   save            generate fresh seed + save (shutdown behavior)
//!   load            print seed info
//!
//! Env: SIGMAOS_RANDOM_SEED.

use std::process::ExitCode;

use systemd_random_seed::{
    boot_load, generate_seed, inspect, load_seed, nonzero_fraction, save_seed, shutdown_save,
    SEED_SIZE,
};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-systemd-random-seed: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-systemd-random-seed <status|boot|save|load> [size]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "status" => match inspect() {
            Ok(i) => {
                println!("exists: {}", i.exists);
                println!("size: {}", i.size);
                println!("all_zero: {}", i.all_zero);
                println!("big_enough: {}", i.big_enough);
                println!("head: {}", i.head_hex);
                if let Ok(b) = load_seed() {
                    println!("nonzero_fraction: {:.3}", nonzero_fraction(&b));
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "boot" => match boot_load() {
            Ok(true) => {
                println!("seed loaded (valid)");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("no usable seed");
                ExitCode::from(1)
            }
            Err(e) => fail(e),
        },
        "save" => {
            let size: usize = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(SEED_SIZE);
            match shutdown_save(size) {
                Ok(()) => {
                    println!("saved {size}-byte seed");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "gen" => {
            let size: usize = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(SEED_SIZE);
            match generate_seed(size) {
                Ok(s) => {
                    println!("generated {} bytes", s.len());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "write" => {
            // write provided hex/bytes to seed path
            let Some(hex) = args.get(1) else {
                return usage();
            };
            let bytes: Result<Vec<u8>, _> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..(i + 2).min(hex.len())], 16))
                .collect();
            match bytes {
                Ok(b) => match save_seed(&b) {
                    Ok(()) => {
                        println!("wrote {} bytes", b.len());
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                },
                Err(_) => fail("invalid hex"),
            }
        }
        _ => usage(),
    }
}
