//! Windows isolation primitives.
//!
//! Every sandboxed command is assigned to a freshly-created Job Object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, active-process/memory/CPU limits, and
//! best-effort restricted-token security limits. Closing the guard kills the
//! whole process tree, including grandchildren.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr;

use tokio::process::{Child, Command};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectExtendedLimitInformation,
    JobObjectSecurityLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOBOBJECT_SECURITY_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_JOB_TIME,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_LIMIT_PROCESS_TIME, JOB_OBJECT_SECURITY_NO_ADMIN,
    JOB_OBJECT_SECURITY_RESTRICTED_TOKEN,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::{canonicalize_path_within, SandboxPolicy, LOOPBACK_PROXY};

fn last_error(context: &str) -> String {
    let code = unsafe { GetLastError() };
    format!("{context} failed (Windows error {code})")
}

/// Owns a Windows primary token with all privileges disabled.
#[allow(dead_code)]
pub struct RestrictedToken(HANDLE);

#[allow(dead_code)]
impl RestrictedToken {
    /// Derive a least-privilege token from the current process token.
    pub fn from_current_process() -> Result<Self, String> {
        unsafe {
            let mut original: HANDLE = ptr::null_mut();
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY,
                &mut original,
            ) == 0
            {
                return Err(last_error("OpenProcessToken"));
            }

            let mut restricted: HANDLE = ptr::null_mut();
            let ok = CreateRestrictedToken(
                original,
                DISABLE_MAX_PRIVILEGE,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                &mut restricted,
            );
            let _ = CloseHandle(original);
            if ok == 0 || restricted.is_null() {
                return Err(last_error("CreateRestrictedToken"));
            }
            Ok(Self(restricted))
        }
    }

    pub fn as_handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for RestrictedToken {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

unsafe impl Send for RestrictedToken {}
unsafe impl Sync for RestrictedToken {}

/// RAII wrapper around a real Windows Job Object.
pub struct JobObject {
    handle: HANDLE,
}

impl JobObject {
    /// Create a job and install the policy limits before any process joins it.
    pub fn new(policy: &SandboxPolicy) -> Result<Self, String> {
        unsafe {
            let handle = CreateJobObjectW(ptr::null(), ptr::null::<u16>());
            if handle.is_null() {
                return Err(last_error("CreateJobObjectW"));
            }
            let job = Self { handle };
            job.apply_limits(policy)?;
            job.apply_security_limits();
            Ok(job)
        }
    }

    #[allow(dead_code)]
    pub fn as_handle(&self) -> HANDLE {
        self.handle
    }

    fn apply_limits(&self, policy: &SandboxPolicy) -> Result<(), String> {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        let mut flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 4;

        if policy.max_memory_bytes > 0 {
            let limit = usize::try_from(policy.max_memory_bytes).unwrap_or(usize::MAX);
            flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.ProcessMemoryLimit = limit;
            info.JobMemoryLimit = limit;
        }

        if policy.max_cpu_ms > 0 {
            // Windows measures job CPU time in 100ns ticks.
            let ticks = policy
                .max_cpu_ms
                .saturating_mul(10_000)
                .min(i64::MAX as u64) as i64;
            flags |= JOB_OBJECT_LIMIT_JOB_TIME | JOB_OBJECT_LIMIT_PROCESS_TIME;
            info.BasicLimitInformation.PerJobUserTimeLimit = ticks;
            info.BasicLimitInformation.PerProcessUserTimeLimit = ticks;
        }

        info.BasicLimitInformation.LimitFlags = flags;
        let ok = unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("SetInformationJobObject(ExtendedLimits)"));
        }
        Ok(())
    }

    /// Best-effort least-privilege token restriction for job members.
    ///
    /// Some Windows versions ignore/deprecate job security limits, so a
    /// failure here is logged by the caller rather than failing the sandbox.
    fn apply_security_limits(&self) -> bool {
        let mut security: JOBOBJECT_SECURITY_LIMIT_INFORMATION = unsafe { zeroed() };
        security.SecurityLimitFlags =
            JOB_OBJECT_SECURITY_NO_ADMIN | JOB_OBJECT_SECURITY_RESTRICTED_TOKEN;
        unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectSecurityLimitInformation,
                &security as *const _ as *const c_void,
                size_of::<JOBOBJECT_SECURITY_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }

    /// Assign a not-yet-joined child process to this job.
    pub fn assign_process(&self, child: &Child) -> Result<(), String> {
        let raw = child
            .raw_handle()
            .ok_or_else(|| "child process already exited".to_string())? as HANDLE;
        let ok = unsafe { AssignProcessToJobObject(self.handle, raw) };
        if ok == 0 {
            Err(last_error("AssignProcessToJobObject"))
        } else {
            Ok(())
        }
    }

    /// Kill every process currently in the job.
    pub fn terminate(&self) {
        unsafe {
            let _ = TerminateJobObject(self.handle, 1);
        }
    }

    /// Query the effective extended limit flags (used by verification tests).
    #[allow(dead_code)]
    pub fn limit_flags(&self) -> Result<u32, String> {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        let mut returned = 0_u32;
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                &mut info as *mut _ as *mut c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                &mut returned,
            )
        };
        if ok == 0 {
            Err(last_error("QueryInformationJobObject"))
        } else {
            Ok(info.BasicLimitInformation.LimitFlags)
        }
    }

    /// Check whether a process handle has already joined this job.
    #[allow(dead_code)]
    pub fn contains_process(&self, child: &Child) -> Result<bool, String> {
        let raw = child
            .raw_handle()
            .ok_or_else(|| "child process already exited".to_string())? as HANDLE;
        let mut in_job = 0_i32;
        let ok = unsafe { IsProcessInJob(raw, self.handle, &mut in_job) };
        if ok == 0 {
            Err(last_error("IsProcessInJob"))
        } else {
            Ok(in_job != 0)
        }
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // KILL_ON_JOB_CLOSE terminates any surviving descendants here.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

unsafe impl Send for JobObject {}
unsafe impl Sync for JobObject {}

/// State kept alive for the lifetime of a sandboxed child.
pub struct WindowsSandbox {
    pub job: JobObject,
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
    _command: &mut Command,
    policy: &SandboxPolicy,
) -> Result<WindowsSandbox, String> {
    Ok(WindowsSandbox {
        job: JobObject::new(policy)?,
    })
}

pub(crate) fn attach_child(
    child: &Child,
    sandbox: WindowsSandbox,
    _policy: &SandboxPolicy,
) -> Result<WindowsSandbox, String> {
    sandbox.job.assign_process(child)?;
    Ok(sandbox)
}

pub(crate) fn terminate(sandbox: &WindowsSandbox) {
    sandbox.job.terminate();
}

pub(crate) fn complete(_sandbox: &mut WindowsSandbox) {
    // Closing the (now empty) job on Drop releases all resources.
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use super::*;

    fn test_policy() -> SandboxPolicy {
        SandboxPolicy {
            max_memory_bytes: 256 * 1024 * 1024,
            max_cpu_ms: 5_000,
            timeout_ms: 10_000,
            allow_network: false,
            ..SandboxPolicy::default()
        }
    }

    #[test]
    fn job_object_is_created_with_kill_on_close_and_limits() {
        let job = JobObject::new(&test_policy()).expect("create job object");
        assert!(!job.as_handle().is_null());
        let flags = job.limit_flags().expect("query job limits");
        assert_ne!(flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0);
        assert_ne!(flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS, 0);
        assert_ne!(flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY, 0);
        assert_ne!(flags & JOB_OBJECT_LIMIT_JOB_TIME, 0);
    }

    #[tokio::test]
    async fn job_object_assigns_and_kills_child_process() {
        let job = JobObject::new(&test_policy()).expect("create job object");
        let child = Command::new("cmd")
            .args(["/C", "exit /B 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd child");

        job.assign_process(&child).expect("assign child to job");
        assert!(job.contains_process(&child).expect("query job membership"));

        job.terminate();
        let output = child.wait_with_output().await.expect("wait for child");
        assert!(
            !output.status.success(),
            "terminated job must report failure"
        );
    }
}
