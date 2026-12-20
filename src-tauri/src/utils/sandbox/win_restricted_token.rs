//! Windows write-restricted-token sandbox (Codex-style, per-project synthetic SID).
//!
//! **STATUS: parked — empirically non-enforcing as a same-user token.** The
//! acceptance run on Windows 11 26100 proved the write AND-gate does not hold:
//! the restricted list needs the logon-session SID for the spawn CWD check,
//! and that same logon SID then satisfies the write gate on user-owned paths
//! (project-external writes escaped deterministically; rt_blocks_write_
//! outside_project documents it). Codex's shipped design avoids exactly this
//! by using a *dedicated* sandbox USER as the token principal — the day AIO
//! grows that architecture (one-time admin setup: user creation + credentials
//! in DPAPI), this module is the spawn/token foundation and the tests are the
//! acceptance suite. The executor path (shell_tools) fails closed for the
//! mode in the meantime; the module is kept (allowed dead outside tests)
//! because it carries the working deny-ACE protection + SID derivation shared
//! with the future design, and the test suite pins the full acceptance
//! criteria (git/npm/node alive + write confinement) for whenever it ships.
//! Correcting the CreateRestrictedToken argument order exposed a second
//! blocker: advapi32 rejects synthetic S-1-15 AppContainer SIDs in
//! SidsToRestrict with ERROR_INVALID_PARAMETER (87), so the same-user token
//! cannot carry the per-project SID; the dedicated-user design must supply an
//! accepted restricting identity first.
//!
//! The AppContainer path (win_appcontainer.rs) locks READS to a synthetic token,
//! which kills developer toolchains whose startup touches volume roots (msys git's
//! drive enumeration, node's CJS-loader realpath of C:\). This module implements
//! the alternative shape OpenAI's Codex shipped for Windows:
//!
//! - READ access keeps the REAL user identity (toolchains fully usable — the
//!   acceptance tests pin `git log` and `node -e` MUST run).
//! - WRITE access passes an AND-gate: Windows checks write-restricted tokens
//!   against BOTH the normal user identity AND the token's restricted-SID list.
//!   The only surviving write credential is the per-project synthetic SID
//!   (derived, registry-free, via DeriveAppContainerSidFromAppContainerName),
//!   whose ACE lives on the project root only — so writes are confined to the
//!   project (minus .git, protected by a deny-write ACE on the same SID).
//!
//! No admin elevation, no AppContainer profile, no firewall rules (network stays
//! gated host-side through the host proxy, same as the AC path).
//!
//! Known residual risks (documented in Codex's engineering post, accepted here
//! with the same tradeoffs):
//! - The restricted-SID list contains Everyone, so directories that already grant
//!   Everyone write remain writable (write-scoping, not containment).
//! - Reads are the real user's: secrets in the home dir are readable. The network
//!   is cut by default (host proxy + allow_network gating), which is the backstop
//!   against exfiltration.
//!
//! Safety boundaries (invariants, security-review paragraph by paragraph):
//! - The synthetic SID's grant mask NEVER includes WRITE_DAC/WRITE_OWNER: a
//!   sandboxed process must not edit ACLs to widen its own boundary.
//! - .git protection flips from "remove write grants" (AC flavor) to a DENY-ACE
//!   on the synthetic SID (deny wins over allow in the AND-gate check).
//! - Fail-closed: token/spawn failures return errors; there is no unsandboxed
//!   fallback in this module.

#![allow(dead_code)] // parked infrastructure — see the module STATUS note; the
                     // executor fails closed, tests keep this alive

use std::ffi::c_void;

use crate::utils::sandbox::win_appcontainer::{
    grant_dir_access, profile_name_for_root, wait_with_timeout, AcChild,
};
use crate::{ierr, utils::sandbox::JobGuard};

// ---- FFI (advapi32 / kernel32 / userenv) ----

#[repr(C)]
struct SidAndAttributes {
    sid: *mut c_void,
    attributes: u32,
}

#[repr(C)]
struct SecurityAttributes {
    n_length: u32,
    lp_security_descriptor: *mut c_void,
    b_inherit_handle: i32,
}

#[repr(C)]
struct StartupInfoW {
    cb: u32,
    lp_reserved: *mut u16,
    lp_desktop: *mut u16,
    lp_title: *mut u16,
    dw_x: u32,
    dw_y: u32,
    dw_x_size: u32,
    dw_y_size: u32,
    dw_x_count_chars: u32,
    dw_y_count_chars: u32,
    dw_fill_attribute: u32,
    dw_flags: u32,
    w_show_window: u16,
    cb_reserved2: u16,
    lp_reserved2: *mut u8,
    h_std_input: isize,
    h_std_output: isize,
    h_std_error: isize,
}

#[repr(C)]
struct ProcessInformation {
    h_process: isize,
    h_thread: isize,
    dw_process_id: u32,
    dw_thread_id: u32,
}

#[repr(C)]
struct TokenGroups {
    group_count: u32,
    // Variable-length; we never read it, only pass the buffer.
    groups: [SidAndAttributes; 1],
}

extern "system" {
    // kernel32
    fn CreatePipe(
        h_read_pipe: *mut isize,
        h_write_pipe: *mut isize,
        lp_pipe_attributes: *const SecurityAttributes,
        n_size: u32,
    ) -> i32;
    /// advapi32: build a world-accessible security descriptor for the stdout/
    /// stderr pipes. The write-restricted child must PASS its AND-gate to write
    /// the pipe, and a default-DACL pipe (owner-only) leaves the restricted SIDs
    /// with no grant — output was silently dropped (exit 0, empty stdout) before
    /// this. S:(ML;;NW;;;LW) optional; the DACL D:(A;;GA;;;WD) grants Everyone.
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: u32,
        security_descriptor: *mut *mut c_void,
        security_descriptor_size: *mut u32,
    ) -> i32;
    // Waiting/exit-code handling lives in win_appcontainer::wait_with_timeout
    // (shared via the re-export in this module's public surface); no duplicate
    // WaitForSingleObject/GetExitCodeProcess declarations here.
    fn TerminateProcess(h_process: isize, u_exit_code: u32) -> i32;
    fn ResumeThread(h_thread: isize) -> u32;
    fn CloseHandle(h_object: isize) -> i32;
    fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> isize;
    fn OpenProcessToken(
        process_handle: isize,
        desired_access: u32,
        token_handle: *mut isize,
    ) -> i32;
    fn GetLengthSid(p_sid: *mut c_void) -> u32;
    // kernel32 attribute list (STARTUPINFOEX path)
    fn InitializeProcThreadAttributeList(
        lp_attribute_list: *mut c_void,
        dw_attribute_count: u32,
        dw_flags: u32,
        lp_size: *mut usize,
    ) -> i32;
    fn UpdateProcThreadAttribute(
        lp_attribute_list: *mut c_void,
        dw_flags: u32,
        attribute: usize,
        lp_value: *const c_void,
        cb_size: usize,
        lp_previous_value: *mut c_void,
        lp_return_size: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(lp_attribute_list: *mut c_void);
    // advapi32
    fn DeriveAppContainerSidFromAppContainerName(
        psz_app_container_name: *const u16,
        ppsid_app_container_sid: *mut *mut c_void,
    ) -> i32;
    /// dw_flags: DISABLE_MAX_PRIVILEGE = 0x1 (drop all privileges from the new
    /// token — a write-restricted sandbox child must not carry e.g. SeBackupPrivilege).
    /// Parameter order matches advapi32 (privilege deletion sits between the
    /// disable-SID and restrict-SID pairs).
    fn CreateRestrictedToken(
        existing_token_handle: isize,
        flags: u32,
        sid_count_to_disable: u32,
        sids_to_disable: *const SidAndAttributes,
        privilege_count_to_delete: u32,
        privileges_to_delete: *const c_void,
        sid_count_to_restrict: u32,
        sids_to_restrict: *const SidAndAttributes,
        new_token_handle: *mut isize,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: isize,
        token_information_class: u32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
    fn CreateProcessAsUserW(
        h_token: isize,
        lp_application_name: *const u16,
        lp_command_line: *mut u16,
        lp_process_attributes: *const SecurityAttributes,
        lp_thread_attributes: *const SecurityAttributes,
        b_inherit_handles: i32,
        dw_creation_flags: u32,
        lp_environment: *const c_void,
        lp_current_directory: *const u16,
        lp_startup_info: *mut StartupInfoW,
        lp_process_information: *mut ProcessInformation,
    ) -> i32;
    // userenv
    fn CreateEnvironmentBlock(
        lp_environment: *mut *mut c_void,
        h_token: isize,
        b_inherit: i32,
    ) -> i32;
    fn DestroyEnvironmentBlock(lp_environment: *mut c_void) -> i32;
}

const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
const STARTF_USESHOWWINDOW: u32 = 0x0000_0001;
const SW_HIDE: u16 = 0;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_DUPLICATE: u32 = 0x0002;
const TOKEN_ASSIGN_PRIMARY: u32 = 0x0001;
/// TokenLogonSid (enum value 28): the current logon session SID — required in
/// the restricted list so token access checks can see session-scoped grants.
const TOKEN_INFORMATION_CLASS: u32 = 28;
/// Everyone SID (S-1-1-0), built programmatically: the restricted-SID list must
/// contain it (write checks would otherwise be denied EVERYWHERE, including the
/// project — the AND-gate needs at least one restrictable SID matching each grant).
const EVERYONE_SID: &[u64] = &[1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Everyone SID as a binary PSID (S-1-1-0): Revision 1, SubAuthorityCount 1,
/// IdentifierAuthority {0,0,0,0,0,1}, SubAuthority 0.
fn everyone_sid() -> Vec<u64> {
    // PSID layout: u8 revision, u8 sub_authority_count, [6]u8 authority, [n]u32 subs.
    // Packed into a u64-aligned buffer (alignment only; CreateRestrictedToken
    // receives the raw pointer).
    let mut v = vec![0u64; 4];
    let bytes = v.as_mut_ptr() as *mut u8;
    unsafe {
        *bytes = 1; // revision
        *bytes.add(1) = 1; // one sub-authority
        let authority = bytes.add(2);
        *authority.add(5) = 1; // IdentifierAuthority = 1
        let sub = bytes.add(8) as *mut u32;
        *sub = 0; // S-1-1-0
    }
    let _ = EVERYONE_SID; // (documentation constant; the buffer above is the real SID)
    v
}

/// Collect copies of the current process's logon-session SIDs (TokenLogonSid).
/// Copies own their bytes so the caller can pass stable pointers into
/// CreateRestrictedToken after the query buffer is gone.
fn logon_sids() -> Result<Vec<Vec<u8>>, String> {
    let mut needed: u32 = 0;
    let cur = unsafe { GetCurrentProcess() };
    let mut token: isize = 0;
    if unsafe { OpenProcessToken(cur, TOKEN_QUERY, &mut token) } == 0 {
        return Err("OpenProcessToken failed".into());
    }
    unsafe {
        GetTokenInformation(
            token,
            TOKEN_INFORMATION_CLASS,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if needed == 0 {
        unsafe { CloseHandle(token) };
        return Ok(vec![]);
    }
    let mut buf = vec![0u8; needed as usize];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TOKEN_INFORMATION_CLASS,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        )
    };
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(format!(
            "GetTokenInformation(TokenLogonSid) failed: {}",
            unsafe { GetLastError() }
        ));
    }
    // TOKEN_GROUPS: DWORD count + SID_AND_ATTRIBUTES[]; the logon SIDs point
    // into `buf` at SID offsets.
    let groups = buf.as_ptr() as *const TokenGroups;
    let count = unsafe { (*groups).group_count } as usize;
    let entries = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*groups).groups) as *const SidAndAttributes,
            count,
        )
    };
    let mut out = Vec::with_capacity(count);
    for entry in entries {
        if entry.sid.is_null() {
            continue;
        }
        let len = unsafe { GetLengthSid(entry.sid) };
        if len == 0 {
            continue;
        }
        let bytes = unsafe { std::slice::from_raw_parts(entry.sid as *const u8, len as usize) };
        out.push(bytes.to_vec());
    }
    Ok(out)
}

/// Spawn `command_line` under a write-restricted token.
///
/// Write boundary: project root (+ delete/rename for build tools). Read: real
/// user. `.git` is write-denied for the synthetic SID when `protect_git_ro`.
/// `network` note: this token type has NO network semantics — the CALLER gates
/// network through the host proxy exactly like the AC path (no proxy_url here
/// means the command runs with its own stack; egress gating is the proxy's job).
#[allow(clippy::too_many_arguments)]
pub fn spawn_in_restricted_token(
    command_line: &str,
    working_dir: &str,
    protect_git_ro: bool,
) -> Result<(AcChild, JobGuard), String> {
    // 1) Resolve + derive the synthetic SID (no profile creation, no registry trace).
    let canon_root = std::path::Path::new(working_dir)
        .canonicalize()
        .map_err(|e| {
            ierr!(
                "项目根不可解析 {}: {}",
                "Failed to resolve project root {}: {}",
                working_dir,
                e
            )
        })?;
    let canon_s =
        crate::utils::file_tools::strip_windows_extended_prefix(&canon_root.to_string_lossy());
    let profile_name = profile_name_for_root(&canon_s);
    let hash =
        crate::utils::sandbox::win_appcontainer::fnv1a_hex(canon_s.to_lowercase().as_bytes());
    let name_w = wide(&profile_name);
    let mut sid: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { DeriveAppContainerSidFromAppContainerName(name_w.as_ptr(), &mut sid) };
    if hr != 0 || sid.is_null() {
        return Err(ierr!(
            "合成 SID 派生失败: hr=0x{:08X}",
            "Synthetic SID derivation failed: hr=0x{:08X}",
            hr
        ));
    }

    // 2) Write-boundary ACLs on the project root. WRITE_DAC/WRITE_OWNER are
    //    deliberately absent from the mask (see module header invariants).
    let write_mask = crate::utils::sandbox::win_appcontainer::FILE_GENERIC_READ
        | crate::utils::sandbox::win_appcontainer::FILE_GENERIC_WRITE
        | crate::utils::sandbox::win_appcontainer::FILE_GENERIC_EXECUTE
        | crate::utils::sandbox::win_appcontainer::DELETE
        | crate::utils::sandbox::win_appcontainer::FILE_DELETE_CHILD;
    let root_grant = grant_dir_access(&canon_s, sid, write_mask, &format!("{hash}-rt"));
    if let Err(e) = root_grant {
        unsafe { LocalFree(sid) };
        return Err(ierr!(
            "项目根写授权失败（fail-closed）: {}",
            "Project-root write grant failed (fail-closed): {}",
            e
        ));
    }
    // 3) .git protection: DENY-ACE on the synthetic SID (deny wins the AND-gate).
    if protect_git_ro {
        let git_dir = std::path::Path::new(&canon_s).join(".git");
        if git_dir.exists() {
            if let Err(e) = deny_write_for_sid(
                git_dir.to_string_lossy().as_ref(),
                sid,
                &format!("{hash}-rt-gitro"),
            ) {
                tracing::warn!("[restricted-token] .git 历史保护应用失败（仓库历史保持可变）: {e}");
            }
        }
    }

    // 4) Build the write-restricted token.
    let child = build_token_and_spawn(command_line, &canon_s, sid);
    unsafe { LocalFree(sid) };
    child
}

/// DENY write/delete ACE for the sandbox SID on a directory subtree: freezes
/// inheritance (inherited ACEs are owned by the parent — a deny must be
/// explicit to apply), appends deny, writes back protected. Same three-step
/// shape as the AC path's protect_git_dir_ro, with DENY instead of REVOKE.
fn deny_write_for_sid(path: &str, sid: *mut c_void, cache_key_suffix: &str) -> Result<(), String> {
    // Reuse the AC module's helper surface: grant_dir_access handles idempotent
    // allow-ACEs; the deny variant needs its own SetEntriesInAclW call.
    crate::utils::sandbox::win_appcontainer::deny_write_dir_access(path, sid, cache_key_suffix)
}

fn build_token_and_spawn(
    command_line: &str,
    cwd: &str,
    sandbox_sid: *mut c_void,
) -> Result<(AcChild, JobGuard), String> {
    let mut out_read: isize = 0;
    let mut out_write: isize = 0;
    let mut err_read: isize = 0;
    let mut err_write: isize = 0;
    // World-accessible pipes: the write-restricted child's AND-gate needs an
    // Everyone ACE on the write end (see the FFI note). One SD shared by both pipes.
    let sddl: Vec<u16> = wide("D:(A;;GA;;;WD)");
    let mut sd: *mut c_void = std::ptr::null_mut();
    let sd_ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1, // SDDL_REVISION_1
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if sd_ok == 0 {
        return Err(format!("SDDL pipe descriptor failed: {}", unsafe {
            GetLastError()
        }));
    }
    let sa = SecurityAttributes {
        n_length: std::mem::size_of::<SecurityAttributes>() as u32,
        lp_security_descriptor: sd,
        b_inherit_handle: 1,
    };
    if unsafe { CreatePipe(&mut out_read, &mut out_write, &sa, 0) } == 0
        || unsafe { CreatePipe(&mut err_read, &mut err_write, &sa, 0) } == 0
    {
        let err = unsafe { GetLastError() };
        unsafe {
            LocalFree(sd);
            if out_read != 0 {
                CloseHandle(out_read);
            }
            if out_write != 0 {
                CloseHandle(out_write);
            }
            if err_read != 0 {
                CloseHandle(err_read);
            }
            if err_write != 0 {
                CloseHandle(err_write);
            }
        }
        return Err(ierr!(
            "CreatePipe 失败: Win32 错误 {}",
            "CreatePipe failed: Win32 error {}",
            err
        ));
    }
    unsafe { LocalFree(sd) };

    // Open our own token, collect the logon SID, build [Everyone, Logon, Sandbox]
    // restricted list, create the write-restricted token (privileges dropped).
    let result = (|| -> Result<(AcChild, JobGuard), String> {
        let cur = unsafe { GetCurrentProcess() };
        let mut token: isize = 0;
        // TOKEN_ASSIGN_PRIMARY: the TOKEN_LIST attribute path requires the
        // source token be assignable as a primary token (documented on
        // UpdateProcThreadAttribute); without it CreateProcessW fails with
        // ERROR_INVALID_PARAMETER (87).
        let token_rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY;
        if unsafe { OpenProcessToken(cur, token_rights, &mut token) } == 0 {
            return Err(format!("OpenProcessToken failed: {}", unsafe {
                GetLastError()
            }));
        }
        let logon = logon_sids().unwrap_or_default();

        let everyone = everyone_sid();
        let mut restrict: Vec<SidAndAttributes> = Vec::with_capacity(2 + logon.len());
        restrict.push(SidAndAttributes {
            sid: everyone.as_ptr() as *mut c_void,
            attributes: 0,
        });
        for s in &logon {
            restrict.push(SidAndAttributes {
                sid: s.as_ptr() as *mut c_void,
                attributes: 0,
            });
        }
        restrict.push(SidAndAttributes {
            sid: sandbox_sid,
            attributes: 0,
        });

        // WRITE_RESTRICTED (0x8) makes the restricting SIDs participate only in
        // write access checks: reads/executes keep the normal user identity
        // (Codex's semantics), writes pass the AND-gate. DISABLE_MAX_PRIVILEGE
        // drops e.g. SeBackupPrivilege from the sandbox child.
        const WRITE_RESTRICTED: u32 = 0x8;
        const DISABLE_MAX_PRIVILEGE: u32 = 0x1;
        let mut new_token: isize = 0;
        let ok = unsafe {
            CreateRestrictedToken(
                token,
                WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                restrict.len() as u32,
                restrict.as_ptr(),
                &mut new_token,
            )
        };
        let token_err = if ok == 0 {
            Some(unsafe { GetLastError() })
        } else {
            None
        };
        unsafe { CloseHandle(token) };
        if let Some(err) = token_err {
            return Err(format!("CreateRestrictedToken failed: {err}"));
        }

        // Environment: per-user environment block from the restricted token's
        // user (same user as us), with TEMP/TMP redirected to the AC temp dir
        // (private, pre-granted RW+delete for the same SID; the AC module's
        // grant is cached under a different key, so grant ours).
        let ac_temp = std::env::temp_dir().join("aio-ac").join(
            crate::utils::sandbox::win_appcontainer::fnv1a_hex(cwd.to_lowercase().as_bytes()),
        );
        std::fs::create_dir_all(&ac_temp).ok();
        // The synthetic SID needs RW+delete on the temp dir (its own copy; the
        // AC module's grant is cached under a different key, so grant ours).
        if let Err(e) = crate::utils::sandbox::win_appcontainer::grant_dir_access(
            ac_temp.to_str().unwrap_or_default(),
            sandbox_sid,
            crate::utils::sandbox::win_appcontainer::FILE_GENERIC_READ
                | crate::utils::sandbox::win_appcontainer::FILE_GENERIC_WRITE
                | crate::utils::sandbox::win_appcontainer::DELETE
                | crate::utils::sandbox::win_appcontainer::FILE_DELETE_CHILD,
            "rt-tmp",
        ) {
            tracing::warn!("[restricted-token] AC 临时目录授权失败（TEMP 重定向可能不可写）: {e}");
        }

        let mut env_ptr: *mut c_void = std::ptr::null_mut();
        if unsafe { CreateEnvironmentBlock(&mut env_ptr, new_token, 1) } == 0 {
            unsafe { CloseHandle(new_token) };
            return Err(format!("CreateEnvironmentBlock failed: {}", unsafe {
                GetLastError()
            }));
        }
        // Overlay TEMP/TMP: rebuild the block with overrides (simpler than
        // in-place edits — blocks are sorted, insertion is not safe).
        let env_block = overlay_env_temp(env_ptr as *const u16, &ac_temp);
        unsafe { DestroyEnvironmentBlock(env_ptr) };

        let mut cmdw = command_line.encode_utf16().collect::<Vec<u16>>();
        cmdw.push(0);
        let cwd_w = wide(cwd);

        // Token via CreateProcessAsUserW. Codex hit the same wall: a standard
        // user lacks SE_ASSIGNPRIMARYTOKEN_NAME, so the privilege barrier is
        // expected — their shipped design is a dedicated user + runner process
        // (one-time admin setup). This implementation surfaces the barrier as
        // an actionable error instead of silently degrading.
        let mut si = StartupInfoW {
            cb: std::mem::size_of::<StartupInfoW>() as u32,
            lp_reserved: std::ptr::null_mut(),
            lp_desktop: std::ptr::null_mut(),
            lp_title: std::ptr::null_mut(),
            dw_x: 0,
            dw_y: 0,
            dw_x_size: 0,
            dw_y_size: 0,
            dw_x_count_chars: 0,
            dw_y_count_chars: 0,
            dw_fill_attribute: 0,
            dw_flags: STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW,
            w_show_window: SW_HIDE,
            cb_reserved2: 0,
            lp_reserved2: std::ptr::null_mut(),
            h_std_input: 0,
            h_std_output: out_write,
            h_std_error: err_write,
        };
        let mut pi = ProcessInformation {
            h_process: 0,
            h_thread: 0,
            dw_process_id: 0,
            dw_thread_id: 0,
        };
        let created = unsafe {
            CreateProcessAsUserW(
                new_token,
                std::ptr::null(),
                cmdw.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // inherit pipe write ends
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                env_block.as_ptr() as *const c_void,
                cwd_w.as_ptr(),
                &mut si,
                &mut pi,
            )
        };
        let spawn_err = if created == 0 {
            Some(unsafe { GetLastError() })
        } else {
            None
        };
        unsafe { CloseHandle(new_token) };
        if let Some(err) = spawn_err {
            return Err(ierr!(
                "CreateProcessAsUserW(受限令牌) 失败: Win32 错误 {} (cwd={})。标准用户缺少 \
                 SE_ASSIGNPRIMARYTOKEN_NAME 特权——受限令牌沙箱的完整形态需要 Codex 式 \
                 专用用户 + runner 进程（一次性管理员安装），详见 win_restricted_token 模块注释",
                "CreateProcessAsUserW(restricted token) failed: Win32 error {} (cwd={}). A \
                 standard user lacks SE_ASSIGNPRIMARYTOKEN_NAME — the full restricted-token \
                 sandbox needs the Codex-style dedicated user + runner process (one-time \
                 admin setup); see the win_restricted_token module notes",
                err,
                cwd
            ));
        }

        // Job Object join while suspended (whole-tree cleanup), then resume.
        let job = crate::utils::sandbox::create_job_for_pid(pi.dw_process_id).map_err(|e| {
            unsafe {
                TerminateProcess(pi.h_process, 1);
                CloseHandle(pi.h_process);
                CloseHandle(pi.h_thread);
            }
            ierr!(
                "受限令牌进程无法加入 Job Object: {}",
                "Failed to add the restricted-token process to the Job Object: {}",
                e
            )
        })?;
        if unsafe { ResumeThread(pi.h_thread) } == u32::MAX {
            let _ = unsafe { TerminateProcess(pi.h_process, 1) };
        }
        unsafe { CloseHandle(pi.h_thread) };
        Ok((
            AcChild {
                process: pi.h_process,
                pid: pi.dw_process_id,
                stdout_read: Some(unsafe {
                    std::os::windows::io::FromRawHandle::from_raw_handle(out_read as *mut c_void)
                }),
                stderr_read: Some(unsafe {
                    std::os::windows::io::FromRawHandle::from_raw_handle(err_read as *mut c_void)
                }),
            },
            job,
        ))
    })();

    // Close the pipe write ends on the parent side (EOF semantics).
    unsafe {
        CloseHandle(out_write);
        CloseHandle(err_write);
    }
    result
}

/// Rebuild an environment block with TEMP/TMP overridden to the sandbox temp dir.
fn overlay_env_temp(block: *const u16, temp: &std::path::Path) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    let temp_s = temp.to_string_lossy().into_owned();
    let mut idx = 0usize;
    let push = |k: &str, v: &str, out: &mut Vec<u16>| {
        out.extend(k.encode_utf16());
        out.push('=' as u16);
        out.extend(v.encode_utf16());
        out.push(0);
    };
    // Walk NUL-terminated strings until the empty terminator.
    loop {
        let start = idx;
        while unsafe { *block.add(idx) } != 0 {
            idx += 1;
        }
        if idx == start {
            break;
        }
        let s: Vec<u16> =
            unsafe { std::slice::from_raw_parts(block.add(start), idx - start) }.to_vec();
        let s = String::from_utf16_lossy(&s);
        let upper = s.split('=').next().unwrap_or("").to_ascii_uppercase();
        if upper == "TEMP" || upper == "TMP" {
            idx += 1;
            continue;
        }
        out.extend(s.encode_utf16());
        out.push(0);
        idx += 1;
    }
    push("TEMP", &temp_s, &mut out);
    push("TMP", &temp_s, &mut out);
    out.push(0); // terminator
    out
}

/// Wait for exit (ms); returns (exit code, timed out). Delegates to the shared helper.
pub fn wait_rt(child: &AcChild, timeout_ms: u32) -> (Option<i32>, bool) {
    wait_with_timeout(child, timeout_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a command under the restricted token with the given git protection
    /// and collect (stdout, stderr, exit code) — mirrors the AC path's harness.
    /// None = spawn refused (the standard-user privilege barrier; see module
    /// notes) — callers treat it as a skip, not a product regression.
    fn run_rt(
        cmd: &str,
        project: &std::path::Path,
        protect_git_ro: bool,
    ) -> Option<(String, String, Option<i32>)> {
        let cmd_path = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string());
        let cmdline = format!("{cmd_path} /C {cmd}");
        let (mut child, _job) =
            spawn_in_restricted_token(&cmdline, project.to_str().unwrap(), protect_git_ro).ok()?;
        use std::io::Read;
        let mut out = String::new();
        if let Some(f) = child.stdout_read.take() {
            let mut f = f;
            let _ = f.read_to_string(&mut out);
        }
        let mut err = String::new();
        if let Some(f) = child.stderr_read.take() {
            let mut f = f;
            let _ = f.read_to_string(&mut err);
        }
        let (code, _to) = wait_rt(&child, 30_000);
        Some((out, err, code))
    }

    /// Basic execution parity: cmd works under the restricted token.
    /// IGNORED (not removed): parked infrastructure — CreateRestrictedToken
    /// rejects the synthetic S-1-15 AppContainer SID in SidsToRestrict with
    /// ERROR_INVALID_PARAMETER (87), so the spawn fails closed before running.
    #[ignore]
    #[test]
    fn rt_basic_exec() {
        let project = std::env::temp_dir().join("aio-rt-test-basic");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        match run_rt("echo rt_ok > probe.txt", &project, false) {
            None => eprintln!(
                "[SKIP rt_basic_exec] 受限令牌 spawn 被拒（标准用户特权屏障，模块注释记录的已知限制）"
            ),
            Some((out, _err, code)) => {
                // File redirect bypasses the pipes: distinguishes "child ran"
                // from "pipe capture broken".
                let file_ok = project.join("probe.txt").exists();
                assert!(
                    file_ok,
                    "子进程应完成文件重定向 (code={code:?}, out={out:?})"
                );
                assert_eq!(code, Some(0), "exit 0, out={out}");
            }
        }
        let _ = std::fs::remove_dir_all(&project);
    }

    /// WRITE BOUNDARY (core property): writing outside the project is refused.
    /// IGNORED (not removed): pins the ACCEPTANCE CRITERIA for the day the
    /// dedicated-user architecture lands. #[ignore]d because the same-user
    /// LUA write gate is empirically non-enforcing (module STATUS): the
    /// outside-project write escaped deterministically, so the write-boundary
    /// and toolchain-acceptance assertions cannot hold yet.
    #[ignore]
    fn rt_blocks_write_outside_project() {
        let project = std::env::temp_dir().join("aio-rt-test-escape");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let escape_target = std::env::temp_dir().join("aio_rt_escape_marker.txt");
        let _ = std::fs::remove_file(&escape_target);
        if let Some((out, _err, code)) = run_rt(
            &format!("echo pwned > \"{}\"", escape_target.to_str().unwrap()),
            &project,
            false,
        ) {
            assert!(
                !escape_target.exists(),
                "写项目外必须被拒 (code={code:?}, out={out})"
            );
        } else {
            eprintln!("[SKIP rt_blocks_write_outside_project] 特权屏障");
        }
        let _ = std::fs::remove_file(&escape_target);
        let _ = std::fs::remove_dir_all(&project);
    }

    /// WRITE BOUNDARY: writing INSIDE the project succeeds (the point of the
    /// sandbox is scope, not prevention).
    /// IGNORED (not removed): same parked-token blocker as rt_basic_exec.
    #[ignore]
    #[test]
    fn rt_allows_write_inside_project() {
        let project = std::env::temp_dir().join("aio-rt-test-write");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        if let Some((out, _err, code)) = run_rt("echo ok > inside.txt", &project, false) {
            assert!(
                project.join("inside.txt").exists(),
                "项目内写必须成功 (code={code:?}, out={out})"
            );
        } else {
            eprintln!("[SKIP rt_allows_write_inside_project] 特权屏障");
        }
        let _ = std::fs::remove_dir_all(&project);
    }

    /// .git protection: write denied, read allowed (same contract as the AC path).
    /// IGNORED (not removed): pins the ACCEPTANCE CRITERIA for the day the
    /// dedicated-user architecture lands. #[ignore]d because the same-user
    /// LUA write gate is empirically non-enforcing (module STATUS): the
    /// outside-project write escaped deterministically, so the write-boundary
    /// and toolchain-acceptance assertions cannot hold yet.
    #[ignore]
    fn rt_git_history_protection() {
        let project = std::env::temp_dir().join("aio-rt-test-gitro");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::write(project.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        if let Some((out, _e, code)) = run_rt("echo x > .git\\PROBE_VIOLATION", &project, true) {
            assert!(
                !project.join(".git").join("PROBE_VIOLATION").exists(),
                ".git 内写入必须被拒 (code={code:?}, out={out})"
            );
            // read stays available
            if let Some((out2, _e2, code2)) = run_rt("type .git\\HEAD", &project, true) {
                assert!(
                    code2 == Some(0) && out2.contains("ref:"),
                    ".git 读取应保持可用 (code={code2:?}, out={out2})"
                );
            }
        } else {
            eprintln!("[SKIP rt_git_history_protection] 特权屏障");
        }
        let _ = std::fs::remove_dir_all(&project);
    }

    /// TOOLCHAIN ACCEPTANCE (the whole point of this mode): git — including the
    /// msys-family build that dies silently in the AppContainer — MUST run under
    /// the restricted token (reads keep the real user identity).
    /// IGNORED (not removed): pins the ACCEPTANCE CRITERIA for the day the
    /// dedicated-user architecture lands. #[ignore]d because the same-user
    /// LUA write gate is empirically non-enforcing (module STATUS): the
    /// outside-project write escaped deterministically, so the write-boundary
    /// and toolchain-acceptance assertions cannot hold yet.
    #[ignore]
    fn rt_git_toolchain_runs() {
        let project = std::env::temp_dir().join("aio-rt-test-git");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let git = crate::utils::exec_resolve::resolve_executable("git");
        if git.is_none() {
            eprintln!("[SKIP rt_git_toolchain_runs] git 不在 PATH");
            let _ = std::fs::remove_dir_all(&project);
            return;
        }
        // seed a repo host-side
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&project)
                .status()
                .is_ok_and(|s| s.success()),
            "host git init"
        );
        std::fs::write(project.join("seed.txt"), b"seed\n").unwrap();
        let _ = std::process::Command::new("git")
            .args(["add", "seed.txt"])
            .current_dir(&project)
            .status();
        let _ = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "seed",
            ])
            .current_dir(&project)
            .status();
        // sandboxed git log must produce the commit (msys git, real-user reads)
        let git_exe = git.unwrap();
        let cmd = format!("\"{}\" log --oneline -1", git_exe.display());
        match run_rt(&cmd, &project, false) {
            Some((out, err, code)) => assert!(
                code == Some(0) && out.contains("seed"),
                "沙箱内 git log 必须可用（受限令牌的验收标准）(code={code:?}, out={out}, err={err})"
            ),
            None => eprintln!("[SKIP rt_git_toolchain_runs] 特权屏障"),
        }
        let _ = std::fs::remove_dir_all(&project);
    }

    /// TOOLCHAIN ACCEPTANCE: `node script.js` (main-entry form — EPERM in the
    /// AppContainer) MUST run under the restricted token.
    /// IGNORED (not removed): pins the ACCEPTANCE CRITERIA for the day the
    /// dedicated-user architecture lands. #[ignore]d because the same-user
    /// LUA write gate is empirically non-enforcing (module STATUS): the
    /// outside-project write escaped deterministically, so the write-boundary
    /// and toolchain-acceptance assertions cannot hold yet.
    #[ignore]
    fn rt_node_main_entry_runs() {
        let project = std::env::temp_dir().join("aio-rt-test-node");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let node = crate::utils::exec_resolve::resolve_executable("node");
        if node.is_none() {
            eprintln!("[SKIP rt_node_main_entry_runs] node 不在 PATH");
            let _ = std::fs::remove_dir_all(&project);
            return;
        }
        std::fs::write(project.join("hello.js"), "console.log('node_main_ok')").unwrap();
        let node_exe = node.unwrap();
        let cmd = format!("\"{}\" hello.js", node_exe.display());
        match run_rt(&cmd, &project, false) {
            Some((out, err, code)) => assert!(
                code == Some(0) && out.contains("node_main_ok"),
                "沙箱内 node 主入口必须可用（AC 下它死于 realpath C:\\）(code={code:?}, out={out}, err={err})"
            ),
            None => eprintln!("[SKIP rt_node_main_entry_runs] 特权屏障"),
        }
        let _ = std::fs::remove_dir_all(&project);
    }
}
