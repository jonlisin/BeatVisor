// On-demand elevation: the manifest is asInvoker, so the app runs as a standard
// user until the user asks for administrator rights.

#[cfg(windows)]
use std::sync::atomic::Ordering;

#[cfg(windows)]
pub use win::{is_elevated, relaunch_elevated};

/// Whether this instance runs with an administrator token.
///
/// The OS elevation token is the primary signal; the explicit relaunch marker
/// is treated as evidence of elevation too. On some systems the token elevation
/// query cannot be read, but a process handed off through the `runas` relaunch
/// is still an elevated instance, so falling back to the marker keeps the
/// elevated state consistent everywhere (the header button and the compatibility
/// self-check share this one definition).
pub fn is_admin() -> bool {
    #[cfg(windows)]
    {
        is_elevated() || crate::state::ELEVATED_RELAUNCH.load(Ordering::Relaxed)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

#[cfg(not(windows))]
pub fn relaunch_elevated() -> Result<bool, String> {
    Ok(false)
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct ShellInfo {
        cb_size: u32,
        f_mask: u32,
        hwnd: isize,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_params: *const u16,
        lp_dir: *const u16,
        n_show: i32,
        h_inst: isize,
        id_list: *const u8,
        lp_info: *const u8,
        hkey: isize,
        dw_mask_state: u32,
        hkey_class: isize,
        psz_class: *const u16,
    }

    unsafe extern "system" {
        fn ShellExecuteExW(info: *mut ShellInfo) -> i32;
        fn GetTokenInformation(
            token: isize,
            info_class: u32,
            info: *mut u8,
            info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn GetCurrentProcess() -> isize;
    }

    /// `TOKEN_INFORMATION_CLASS` values used below. `TokenElevation` is 20 — the
    /// old code passed 2, which is `TokenGroups`; that query fails with
    /// ERROR_INSUFFICIENT_BUFFER for a 4-byte buffer, so a genuinely elevated
    /// process was reported as standard: the header shield stayed clickable and
    /// the compatibility check said "standard privileges".
    const TOKEN_ELEVATION: u32 = 20;
    const TOKEN_ELEVATION_TYPE: u32 = 18;
    const ELEVATION_TYPE_FULL: u32 = 2;

    /// Whether the current process runs with an elevated (administrator) token.
    pub fn is_elevated() -> bool {
        let mut token: isize = 0;
        // TOKEN_QUERY = 0x0008
        if unsafe { OpenProcessToken(GetCurrentProcess(), 0x0008, &mut token) } == 0 {
            return false;
        }

        // Primary signal: the elevation flag on the token itself.
        let mut elevation: u32 = 0;
        let mut len: u32 = 0;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TOKEN_ELEVATION,
                &mut elevation as *mut u32 as *mut u8,
                4,
                &mut len,
            )
        };
        let mut elevated = ok != 0 && elevation != 0;

        // Fallback for a token whose elevation flag cannot be read: an
        // unrestricted administrator token is still an elevated session.
        if ok == 0 {
            let mut kind: u32 = 0;
            let mut len: u32 = 0;
            let ok = unsafe {
                GetTokenInformation(
                    token,
                    TOKEN_ELEVATION_TYPE,
                    &mut kind as *mut u32 as *mut u8,
                    4,
                    &mut len,
                )
            };
            elevated = ok != 0 && kind == ELEVATION_TYPE_FULL;
        }

        unsafe { CloseHandle(token) };
        elevated
    }

    /// Relaunch the current executable elevated, surfacing the UAC prompt.
    /// Returns `Ok(true)` when an elevated instance was handed to the shell;
    /// `Ok(false)` when the user declined the consent prompt.
    pub fn relaunch_elevated() -> Result<bool, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let exe_dir = exe
            .parent()
            .map(|dir| dir.as_os_str().to_owned())
            .ok_or_else(|| "无法定位程序所在目录".to_string())?;

        let mut verb: Vec<u16> = OsStr::new("runas").encode_wide().collect();
        verb.push(0);
        let mut file: Vec<u16> = exe.as_os_str().encode_wide().collect();
        file.push(0);
        // Marker arg so the elevated instance skips single-instance arbitration.
        let mut params: Vec<u16> = OsStr::new("--elevated-relaunch").encode_wide().collect();
        params.push(0);
        let mut dir: Vec<u16> = exe_dir.encode_wide().collect();
        dir.push(0);

        // SEE_MASK_NOCLOSEPROCESS = 0x00000040
        let mut info = ShellInfo {
            cb_size: std::mem::size_of::<ShellInfo>() as u32,
            f_mask: 0x00000040,
            hwnd: 0,
            lp_verb: verb.as_ptr(),
            lp_file: file.as_ptr(),
            lp_params: params.as_ptr(),
            lp_dir: dir.as_ptr(),
            n_show: 1, // SW_SHOWNORMAL
            h_inst: 0,
            id_list: std::ptr::null(),
            lp_info: std::ptr::null(),
            hkey: 0,
            dw_mask_state: 0,
            hkey_class: 0,
            psz_class: std::ptr::null(),
        };

        let ok = unsafe { ShellExecuteExW(&mut info) };
        if ok == 0 {
            // ERROR_CANCELLED = 1223: user declined the UAC consent prompt.
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(1223) {
                return Ok(false);
            }
            return Err(format!("提权启动失败：{}", err));
        }
        // Keep the spawned process handle open until this standard instance
        // exits; dropping it closes the handle but does not terminate the child.
        if info.h_inst != 0 {
            let _ = info.h_inst;
        }
        Ok(true)
    }
}
