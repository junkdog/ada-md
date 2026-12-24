//! What `cargo regress` and `cargo throughput` count by: the instructions this process has run
//! outside the kernel, its later threads' among them, on one CPU; and what those counts hang on.

use std::process::Command;
use std::{env, fs};

#[cfg(target_os = "linux")]
pub use linux::{Counter, one_cpu};
#[cfg(not(target_os = "linux"))]
pub use none::{Counter, one_cpu};

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::FromRawFd;

    pub struct Counter(File);

    impl Counter {
        pub fn new() -> Option<Self> {
            // `perf_event_attr` as its first version had it, 64 bytes: the type (hardware, 0) and
            // the size, the event (instructions, 1), and the flags `inherit`, `exclude_kernel` and
            // `exclude_hv`
            let attr: [u64; 8] = [64 << 32, 1, 0, 0, 0, 1 << 1 | 1 << 5 | 1 << 6, 0, 0];
            // SAFETY: `attr` is a valid attribute of the size it says, for the call to read: this
            // process, on any CPU, in no group, without flags
            let fd = unsafe {
                libc::syscall(libc::SYS_perf_event_open, attr.as_ptr(), 0, -1, -1, 0_u64)
            };
            // SAFETY: the call answered with a new descriptor, which nothing else owns
            (fd >= 0).then(|| Self(unsafe { File::from_raw_fd(fd as i32) }))
        }

        pub fn read(&self) -> u64 {
            let mut n = [0; 8];
            (&self.0).read_exact(&mut n).expect("the counter's 8 bytes");
            u64::from_ne_bytes(n)
        }
    }

    /// Keep to one CPU, for ada to work on one thread: on several, which pieces are held at once,
    /// and so the heap's peak, is the scheduler's (a 1 MB note's +22 to +39% from run to run).
    pub fn one_cpu() {
        // SAFETY: a `cpu_set_t` of zeros is an empty one, which the calls read and fill
        unsafe {
            let (mut may, mut one): (libc::cpu_set_t, libc::cpu_set_t) = std::mem::zeroed();
            let size = size_of::<libc::cpu_set_t>();
            if libc::sched_getaffinity(0, size, &mut may) == 0 {
                let mut cpus = 0..libc::CPU_SETSIZE as usize;
                if let Some(cpu) = cpus.find(|&c| libc::CPU_ISSET(c, &may)) {
                    libc::CPU_SET(cpu, &mut one);
                    libc::sched_setaffinity(0, size, &one);
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod none {
    /// There is none to read here.
    pub enum Counter {}

    impl Counter {
        pub fn new() -> Option<Self> {
            None
        }
        pub fn read(&self) -> u64 {
            match *self {}
        }
    }

    pub fn one_cpu() {}
}

/// The compiler and the CPU, which the counts hang on.
pub fn made_on() -> String {
    let rustc = Command::new("rustc").arg("-V").output();
    let rustc = rustc.map_or_else(
        |_| "rustc ?".into(),
        |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    );
    let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let cpu = info
        .lines()
        .find_map(|l| l.strip_prefix("model name")?.split(": ").nth(1));
    format!("{rustc}, {}", cpu.unwrap_or(env::consts::ARCH))
}
