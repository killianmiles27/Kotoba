//! Unix isolation primitives.
//!
//! Uses a dedicated process group plus `setrlimit` in a `pre_exec` hook. No
//! external libc crate is required: the two syscalls we need are declared
//! directly against the platform C ABI.

use std::collections::BTreeMap;
use std::ffi::c_int;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use tokio::process::{Child, Command};

use super::{canonicalize_path_within, SandboxPolicy, LOOPBACK_PROXY};

#[cfg(target_pointer_width = "64")]
type RlimT = u64;
#[cfg(target_pointer_width = "32")]
type RlimT = u32;

#[repr(C)]
#[derive(Clone, Copy)]
struct Rlimit {
    rlim_cur: RlimT,
    rlim_max: RlimT,
}

extern "C" {
    fn setrlimit(resource: c_int, rlim: *const Rlimit) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
}

const RLIMIT_CPU: c_int = 0;
const RLIMIT_DATA: c_int = 2;
const SIGKILL: c_int = 9;

#[cfg(target_os = "linux")]
const RLIMIT_MEMORY: c_int = 9; // RLIMIT_AS
#[cfg(not(target_os = "linux"))]
const RLIMIT_MEMORY: c_int = RLIMIT_DATA; // macOS/BSD: cap data segment

/// State kept alive for the lifetime of a sandboxed child.
pub struct UnixSandbox {
    pgid: Option<u32>,
    armed: bool,
}

impl UnixSandbox {
    fn new() -> Self {
        Self {
            pgid: None,
            armed: true,
        }
    }

    fn terminate(&self) {
        if let Some(pgid) = self.pgid {
            // Negative PID targets the whole process group.
            unsafe {
                let _ = kill(-(pgid as c_int), SIGKILL);
            }
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for UnixSandbox {
    fn drop(&mut self) {
        if self.armed {
            self.terminate();
        }
    }
}

/// Network-deny environment policy used by the shared sanitizer.
pub(crate) fn enforce_network_policy(env: &mut BTreeMap<String, String>, policy: &SandboxPolicy) {
    if policy.allow_network {
        return;
    }
    for name in super::PROXY_ENV_NAMES {
        env.remove(*name);
    }
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "FTP_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "ftp_proxy",
    ] {
        env.insert(name.to_string(), LOOPBACK_PROXY.to_string());
    }
    env.insert("NO_PROXY".to_string(), "*".to_string());
    env.insert("no_proxy".to_string(), "*".to_string());
}

/// Canonicalize `candidate` and reject any escape from `root`.
pub fn validate_path_within(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    canonicalize_path_within(root, candidate)
}

pub(crate) fn prepare_command(
    command: &mut Command,
    policy: &SandboxPolicy,
) -> Result<UnixSandbox, String> {
    // Child becomes leader of a new process group so the guard can kill the
    // full tree (including grandchildren) without signalling our own group.
    command.process_group(0);

    let memory_limit = policy.max_memory_bytes.min(RlimT::MAX as u64) as RlimT;
    let cpu_seconds = policy
        .max_cpu_ms
        .saturating_add(999)
        .div_euclid(1_000)
        .min(RlimT::MAX as u64) as RlimT;

    unsafe {
        command
            .pre_exec(move || {
                if memory_limit > 0 {
                    let limit = Rlimit {
                        rlim_cur: memory_limit,
                        rlim_max: memory_limit,
                    };
                    if setrlimit(RLIMIT_MEMORY, &limit) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                if cpu_seconds > 0 {
                    let limit = Rlimit {
                        rlim_cur: cpu_seconds,
                        rlim_max: cpu_seconds,
                    };
                    if setrlimit(RLIMIT_CPU, &limit) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            })
            .map_err(|e| format!("failed to install sandbox rlimits: {e}"))?;
    }

    Ok(UnixSandbox::new())
}

pub(crate) fn attach_child(
    child: &Child,
    mut sandbox: UnixSandbox,
    _policy: &SandboxPolicy,
) -> Result<UnixSandbox, String> {
    sandbox.pgid = Some(child.id());
    Ok(sandbox)
}

pub(crate) fn terminate(sandbox: &UnixSandbox) {
    sandbox.terminate();
}

pub(crate) fn complete(sandbox: &mut UnixSandbox) {
    sandbox.disarm();
}
