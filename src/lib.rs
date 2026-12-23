// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-systemd-random-seed: systemd random seed file management.
//!
//! systemd-random-seed(8) semantics:
//! - Loads `/var/lib/systemd/random-seed` into the kernel RNG early in
//!   boot via the RNDADDENTROPY ioctl on /dev/urandom.
//! - Saves a fresh seed at shutdown so next boot has fresh entropy.
//! - Size: typically 512 bytes (file may be smaller; nonzero required).
//! - VM images: QEMU `-object rng-random,filename=/var/lib/systemd/random-seed`
//!   passes host entropy to guests.
//! - Seed must contain at least one nonzero byte to be useful.
//!
//! Env: `SIGMAOS_RANDOM_SEED` (path override).

use std::fs;
use std::io;
use std::path::PathBuf;

/// Default seed path.
pub const DEFAULT_SEED_PATH: &str = "/var/lib/systemd/random-seed";

/// Recommended seed size (systemd uses 512 bytes).
pub const SEED_SIZE: usize = 512;

/// Minimum useful seed size.
pub const MIN_SEED_SIZE: usize = 8;

fn seed_path() -> PathBuf {
    std::env::var("SIGMAOS_RANDOM_SEED")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(DEFAULT_SEED_PATH))
}

/// Info about a seed file.
#[derive(Debug, Clone)]
pub struct SeedInfo {
    /// File size in bytes.
    pub size: usize,
    /// Whether file exists.
    pub exists: bool,
    /// Whether all bytes are zero (useless seed).
    pub all_zero: bool,
    /// Whether size meets minimum.
    pub big_enough: bool,
    /// First 4 bytes hex (for display, not secret).
    pub head_hex: String,
}

/// Inspect the seed file.
pub fn inspect() -> io::Result<SeedInfo> {
    let path = seed_path();
    match fs::read(&path) {
        Ok(bytes) => {
            let all_zero = bytes.iter().all(|&b| b == 0);
            let head: String = bytes.iter().take(4).map(|b| format!("{b:02x}")).collect();
            Ok(SeedInfo {
                size: bytes.len(),
                exists: true,
                all_zero,
                big_enough: bytes.len() >= MIN_SEED_SIZE,
                head_hex: head,
            })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(SeedInfo {
            size: 0,
            exists: false,
            all_zero: true,
            big_enough: false,
            head_hex: String::new(),
        }),
        Err(e) => Err(e),
    }
}

/// Validate a seed buffer: nonzero + minimum size.
pub fn validate_seed(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < MIN_SEED_SIZE {
        return Err(format!(
            "seed too small: {} < {} bytes",
            bytes.len(),
            MIN_SEED_SIZE
        ));
    }
    if bytes.iter().all(|&b| b == 0) {
        return Err("seed is all zeros — no entropy".into());
    }
    Ok(())
}

/// Generate a seed from /dev/urandom.
pub fn generate_seed(size: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open("/dev/urandom")?;
    let mut buf = vec![0u8; size];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// Save a seed file atomically (tmp + rename), mode 0600.
pub fn save_seed(bytes: &[u8]) -> io::Result<()> {
    validate_seed(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let path = seed_path();
    let tmp = path.with_extension("seed.tmp");
    {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, &path)?;
    Ok(())
}

/// Load seed bytes.
pub fn load_seed() -> io::Result<Vec<u8>> {
    fs::read(seed_path())
}

/// Credit `bytes` to the kernel RNG via the RNDADDENTROPY ioctl.
#[cfg(unix)]
fn credit_kernel_rng(bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    // asm-generic RNDADDENTROPY ioctl number.
    const RNDADDENTROPY: libc::c_ulong = 0x4008_5203;
    // struct rand_pool_info { __u32 entropy_count; __u32 buf_size; __u32 buf[]; }
    // entropy_count is in bits; report a conservative estimate.
    let words = bytes.len().div_ceil(4);
    let mut info: Vec<libc::c_uint> = Vec::with_capacity(2 + words);
    info.push((bytes.len() * 4) as libc::c_uint);
    info.push(bytes.len() as libc::c_uint);
    for chunk in bytes.chunks(4) {
        let mut w = [0u8; 4];
        w[..chunk.len()].copy_from_slice(chunk);
        info.push(u32::from_ne_bytes(w));
    }
    let f = fs::OpenOptions::new().write(true).open("/dev/urandom")?;
    // SAFETY: `info` is a valid rand_pool_info buffer for the duration of
    // the call; the kernel only reads it.
    let rc = unsafe { libc::ioctl(f.as_raw_fd(), RNDADDENTROPY, info.as_ptr()) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// systemd boot-time behavior: load seed → credit kernel RNG.
/// Returns true if a valid seed was loaded into the kernel.
pub fn boot_load() -> io::Result<bool> {
    let bytes = load_seed()?;
    if validate_seed(&bytes).is_err() {
        return Ok(false);
    }
    #[cfg(unix)]
    credit_kernel_rng(&bytes)?;
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "RNDADDENTROPY requires unix",
    ));
    #[cfg(unix)]
    Ok(true)
}

/// systemd shutdown-time behavior: write fresh seed.
pub fn shutdown_save(size: usize) -> io::Result<()> {
    let seed = generate_seed(size)?;
    save_seed(&seed)
}

/// Estimate entropy quality: fraction of nonzero bytes.
pub fn nonzero_fraction(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    bytes.iter().filter(|&&b| b != 0).count() as f64 / bytes.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Tests mutate the process-global SIGMAOS_RANDOM_SEED; serialize them.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn validate() {
        assert!(validate_seed(&[0u8; 4]).is_err()); // too small
        assert!(validate_seed(&[0u8; 16]).is_err()); // all zero
        assert!(validate_seed(&[1u8; 16]).is_ok());
        assert!(validate_seed(&vec![0u8; 511].into_iter().chain([1]).collect::<Vec<_>>()).is_ok());
    }

    #[test]
    fn generate() {
        let s = generate_seed(64).unwrap();
        assert_eq!(s.len(), 64);
        assert!(nonzero_fraction(&s) > 0.9);
    }

    #[test]
    fn save_load_roundtrip() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("rng-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random-seed");
        std::env::set_var("SIGMAOS_RANDOM_SEED", &path);
        let seed: Vec<u8> = (0..64).map(|i| (i * 7 % 256) as u8).collect();
        save_seed(&seed).unwrap();
        let loaded = load_seed().unwrap();
        assert_eq!(loaded, seed);
        // mode check
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let info = inspect().unwrap();
        assert!(info.exists);
        assert!(info.big_enough);
        std::env::remove_var("SIGMAOS_RANDOM_SEED");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_missing() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("SIGMAOS_RANDOM_SEED", "/nonexistent/seed-xyz");
        let info = inspect().unwrap();
        assert!(!info.exists);
        std::env::remove_var("SIGMAOS_RANDOM_SEED");
    }

    #[test]
    fn live_seed() {
        // may be permission-denied (root-owned 0600) — just report
        match inspect() {
            Ok(i) => eprintln!(
                "seed: exists={} size={} all_zero={} head={}",
                i.exists, i.size, i.all_zero, i.head_hex
            ),
            Err(e) => eprintln!("seed: unreadable ({e})"),
        }
    }
}
