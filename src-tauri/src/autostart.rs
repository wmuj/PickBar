//! Lightweight native autostart management (no third-party plugin / crate).
//!
//! - Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PickBar`
//!   plus awareness of `Explorer\StartupApproved\Run` (Task Manager disables).
//! - macOS: `~/Library/LaunchAgents/PickBar.plist` (LaunchAgent, RunAtLoad).

/// Result of inspecting the OS autostart entry. Some variants are platform
/// specific (`DisabledBySystem` is Windows-only, `Unsupported` is for other
/// OSes), so silence dead-code lints on each platform.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutostartStatus {
    Enabled,
    Missing,
    StalePath,
    DisabledBySystem,
    Unsupported,
}

impl std::fmt::Display for AutostartStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Enabled => "Enabled",
            Self::Missing => "Missing",
            Self::StalePath => "StalePath",
            Self::DisabledBySystem => "DisabledBySystem",
            Self::Unsupported => "Unsupported",
        })
    }
}

pub fn status() -> AutostartStatus {
    platform::status()
}

pub fn is_enabled() -> bool {
    matches!(status(), AutostartStatus::Enabled)
}

pub fn enable() -> Result<(), String> {
    platform::enable()
}

pub fn disable() -> Result<(), String> {
    platform::disable()
}

// ---------------------------------------------------------------------------
// Windows (Registry)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod platform {
    use super::AutostartStatus;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY,
        REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    };

    fn run_subkey() -> PCWSTR {
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
    }

    fn approved_subkey() -> PCWSTR {
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run")
    }

    fn value_name() -> PCWSTR {
        w!("PickBar")
    }

    /// RAII wrapper guaranteeing `RegCloseKey` is always called exactly once.
    struct OwnedHkey(HKEY);

    impl OwnedHkey {
        fn raw(&self) -> HKEY {
            self.0
        }
    }

    impl Drop for OwnedHkey {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    fn empty_hkey() -> HKEY {
        HKEY(std::ptr::null_mut())
    }

    fn open_key(subkey: PCWSTR, access: REG_SAM_FLAGS) -> Result<OwnedHkey, u32> {
        let mut raw = empty_hkey();
        let err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, access, &mut raw) };
        if err == ERROR_SUCCESS {
            Ok(OwnedHkey(raw))
        } else {
            Err(err.0)
        }
    }

    fn open_or_create_key(subkey: PCWSTR) -> Result<OwnedHkey, u32> {
        // Prefer minimal access: on an existing key, asking for full access
        // (as legacy `RegCreateKeyW` does) can be rejected by restricted ACLs
        // or security software, while `KEY_SET_VALUE` succeeds.
        match open_key(subkey, KEY_SET_VALUE) {
            Ok(key) => Ok(key),
            Err(code) if code == ERROR_FILE_NOT_FOUND.0 => {
                let mut raw = empty_hkey();
                // `RegCreateKeyExW` is gated behind the `Win32_Security` feature in the
                // `windows` crate; `RegCreateKeyW` is only used as a fallback when the
                // key does not exist yet, without adding an extra feature.
                let err = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey, &mut raw) };
                if err == ERROR_SUCCESS {
                    Ok(OwnedHkey(raw))
                } else {
                    Err(err.0)
                }
            }
            Err(code) => Err(code),
        }
    }

    fn query_value_bytes(subkey: PCWSTR) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let key = open_key(subkey, KEY_QUERY_VALUE).ok()?;
        let mut ty = REG_VALUE_TYPE(0);
        let mut size: u32 = 0;
        let err = unsafe {
            RegQueryValueExW(
                key.raw(),
                value_name(),
                None,
                Some(&mut ty as *mut REG_VALUE_TYPE),
                None,
                Some(&mut size as *mut u32),
            )
        };
        if err != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let data_ptr = if buf.is_empty() {
            None
        } else {
            Some(buf.as_mut_ptr())
        };
        let err = unsafe {
            RegQueryValueExW(
                key.raw(),
                value_name(),
                None,
                Some(&mut ty as *mut REG_VALUE_TYPE),
                data_ptr,
                Some(&mut size as *mut u32),
            )
        };
        if err != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(size as usize);
        Some((ty, buf))
    }

    fn read_run_value() -> Option<String> {
        let (ty, bytes) = query_value_bytes(run_subkey())?;
        if ty != REG_SZ && ty != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }

    fn read_approved_value() -> Option<Vec<u8>> {
        let (ty, bytes) = query_value_bytes(approved_subkey())?;
        if ty != REG_BINARY {
            return None;
        }
        Some(bytes)
    }

    /// Strip the `\\?\` extended-length prefix for drive paths (e.g. `\\?\C:\...`)
    /// and normalize separators. UNC paths (`\\?\UNC\...`) are left untouched.
    fn normalize_exe_path(raw: &str) -> String {
        let trimmed = raw.trim();
        let stripped = match trimmed.strip_prefix(r"\\?\") {
            Some(rest) if has_drive_prefix(rest) => rest,
            _ => trimmed,
        };
        stripped.replace('/', "\\")
    }

    fn has_drive_prefix(path: &str) -> bool {
        let b = path.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
    }

    fn format_run_command(exe: &str) -> String {
        format!("\"{}\"", normalize_exe_path(exe))
    }

    /// Extract the executable path from a `Run` value. Supports the canonical
    /// quoted form (with or without trailing args) and the legacy unquoted
    /// `auto-launch 0.5.0` form (unquoted, possibly containing spaces, with a
    /// trailing space).
    fn extract_exe_from_command(raw: &str) -> Option<String> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Some(rest) = s.strip_prefix('"') {
            let end = rest.find('"')?;
            let path = &rest[..end];
            return if path.trim().is_empty() {
                None
            } else {
                Some(path.to_string())
            };
        }
        let lower = s.to_ascii_lowercase();
        let mut from = 0;
        while let Some(off) = lower[from..].find(".exe") {
            let end = from + off + 4;
            if end == s.len() || s.as_bytes()[end].is_ascii_whitespace() {
                return Some(s[..end].to_string());
            }
            from = end;
        }
        s.split_whitespace().next().map(|p| p.to_string())
    }

    /// True when `raw` wraps the executable in double quotes as we write it.
    /// Trailing whitespace (legacy `auto-launch`) or unquoted values are rejected
    /// so `status()` reports `StalePath` and startup repairs them.
    fn is_canonically_quoted(raw: &str) -> bool {
        let Some(rest) = raw.strip_prefix('"') else {
            return false;
        };
        let Some(end) = rest.find('"') else {
            return false;
        };
        let tail = &rest[end + 1..];
        if tail.is_empty() {
            return true;
        }
        // Allow arguments after the closing quote, but reject whitespace-only
        // tails (legacy `"path" `) or garbage glued to the closing quote.
        tail.chars().next().map(|c| c.is_whitespace()).unwrap_or(false) && !tail.trim().is_empty()
    }

    fn command_matches_exe(raw: &str, current_exe: &str) -> bool {
        if !is_canonically_quoted(raw) {
            return false;
        }
        let Some(stored) = extract_exe_from_command(raw) else {
            return false;
        };
        normalize_exe_path(&stored).to_lowercase()
            == normalize_exe_path(current_exe).to_lowercase()
    }

    /// `StartupApproved\Run\<name>` is 12 bytes: byte 0 bit 0 marks a disabled
    /// state, and bytes 4..12 hold a FILETIME (non-zero when disabled via Task
    /// Manager). Enabled values look like `[0x02, 0, ...]` or `[0x06, 0, ...]`.
    fn startup_approved_disabled(bytes: &[u8]) -> bool {
        let odd_first_byte = bytes.first().map(|b| (b & 1) != 0).unwrap_or(false);
        let has_timestamp = bytes.len() >= 12 && bytes[4..12].iter().any(|&b| b != 0);
        odd_first_byte || has_timestamp
    }

    /// Pure status decision. `StartupApproved` is checked before path/format
    /// validation so a legacy unquoted command that the user disabled in Task
    /// Manager stays `DisabledBySystem` (never gets auto-repaired/re-enabled).
    fn evaluate_windows_status(
        run_value: Option<&str>,
        approved_bytes: Option<&[u8]>,
        current_exe: &str,
    ) -> AutostartStatus {
        let Some(raw) = run_value else {
            return AutostartStatus::Missing;
        };
        if approved_bytes
            .map(startup_approved_disabled)
            .unwrap_or(false)
        {
            return AutostartStatus::DisabledBySystem;
        }
        if !command_matches_exe(raw, current_exe) {
            return AutostartStatus::StalePath;
        }
        AutostartStatus::Enabled
    }

    pub fn status() -> AutostartStatus {
        let run_value = read_run_value();
        let approved = read_approved_value();
        let current = std::env::current_exe()
            .map(|p| normalize_exe_path(&p.to_string_lossy()))
            .unwrap_or_default();
        evaluate_windows_status(run_value.as_deref(), approved.as_deref(), &current)
    }

    pub fn enable() -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("无法获取当前程序路径，无法设置开机自启动：{}", e))?;
        let exe = normalize_exe_path(&exe.to_string_lossy());
        let command = format_run_command(&exe);
        let wide: Vec<u16> = command
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
        };

        let key = open_or_create_key(run_subkey()).map_err(|code| {
            format!(
                "无法打开系统启动项注册表（错误码 {}）：可能被权限限制，或被火绒等安全软件拦截，请在安全软件中允许 PickBar 添加启动项",
                code
            )
        })?;
        let err = unsafe { RegSetValueExW(key.raw(), value_name(), 0, REG_SZ, Some(bytes)) };
        if err != ERROR_SUCCESS {
            return Err(format!(
                "写入开机启动项失败（错误码 {}）：可能被权限限制，或被火绒等安全软件拦截，请在安全软件中允许 PickBar 添加启动项",
                err.0
            ));
        }
        drop(key);

        // Best-effort: if the user previously disabled PickBar in Task Manager,
        // writing the enabled marker restores it without waiting for a reboot.
        if let Ok(approved) = open_key(approved_subkey(), KEY_SET_VALUE) {
            let enabled_marker: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            unsafe {
                let _ = RegSetValueExW(
                    approved.raw(),
                    value_name(),
                    0,
                    REG_BINARY,
                    Some(&enabled_marker),
                );
            }
        }
        Ok(())
    }

    pub fn disable() -> Result<(), String> {
        match open_key(run_subkey(), KEY_SET_VALUE) {
            Ok(key) => {
                let err = unsafe { RegDeleteValueW(key.raw(), value_name()) };
                if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
                    return Err(format!(
                        "取消开机启动项失败（错误码 {}）：可能被权限限制，或被火绒等安全软件拦截",
                        err.0
                    ));
                }
            }
            Err(code) if code == ERROR_FILE_NOT_FOUND.0 => {}
            Err(code) => {
                return Err(format!(
                    "无法打开系统启动项注册表（错误码 {}）：可能被权限限制，或被火绒等安全软件拦截",
                    code
                ));
            }
        }

        // Best-effort: drop any StartupApproved residue so re-enabling starts clean.
        if let Ok(approved) = open_key(approved_subkey(), KEY_SET_VALUE) {
            unsafe {
                let _ = RegDeleteValueW(approved.raw(), value_name());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn strips_extended_drive_prefix_only() {
            assert_eq!(
                normalize_exe_path(r"\\?\C:\Program Files\PickBar\pickbar.exe"),
                r"C:\Program Files\PickBar\pickbar.exe"
            );
            assert_eq!(
                normalize_exe_path(r"\\?\UNC\server\share\pickbar.exe"),
                r"\\?\UNC\server\share\pickbar.exe"
            );
            assert_eq!(
                normalize_exe_path(r"C:\PickBar\pickbar.exe"),
                r"C:\PickBar\pickbar.exe"
            );
            assert_eq!(
                normalize_exe_path(r"C:/PickBar/pickbar.exe"),
                r"C:\PickBar\pickbar.exe"
            );
        }

        #[test]
        fn formats_quoted_command_without_trailing_space() {
            let cmd = format_run_command(r"C:\Program Files\PickBar\pickbar.exe");
            assert_eq!(cmd, r#""C:\Program Files\PickBar\pickbar.exe""#);
            assert!(!cmd.ends_with(' '));
            assert!(is_canonically_quoted(&cmd));
        }

        #[test]
        fn extracts_exe_path_from_new_and_legacy_commands() {
            assert_eq!(
                extract_exe_from_command(r#""C:\Program Files\PickBar\pickbar.exe""#).as_deref(),
                Some(r"C:\Program Files\PickBar\pickbar.exe")
            );
            assert_eq!(
                extract_exe_from_command(r#""C:\Program Files\PickBar\pickbar.exe" --minimized"#)
                    .as_deref(),
                Some(r"C:\Program Files\PickBar\pickbar.exe")
            );
            assert_eq!(
                extract_exe_from_command(r"C:\Program Files\PickBar\pickbar.exe ").as_deref(),
                Some(r"C:\Program Files\PickBar\pickbar.exe")
            );
            assert_eq!(
                extract_exe_from_command(r"C:\PickBar\pickbar.exe --tray").as_deref(),
                Some(r"C:\PickBar\pickbar.exe")
            );
            assert_eq!(extract_exe_from_command(""), None);
            assert_eq!(extract_exe_from_command(r#""""#), None);
        }

        #[test]
        fn matches_exe_case_insensitively_and_flags_non_canonical_commands() {
            let exe = r"C:\Program Files\PickBar\pickbar.exe";
            assert!(command_matches_exe(
                r#""C:\Program Files\PickBar\pickbar.exe""#,
                exe
            ));
            assert!(command_matches_exe(
                r#""c:\program files\pickbar\PICKBAR.EXE""#,
                exe
            ));
            assert!(command_matches_exe(
                r#""C:\Program Files\PickBar\pickbar.exe" --tray"#,
                exe
            ));
            // Legacy auto-launch 0.5.0: unquoted + trailing space -> stale.
            assert!(!command_matches_exe(
                r"C:\Program Files\PickBar\pickbar.exe ",
                exe
            ));
            // Unquoted path is not the canonical quoted form -> stale.
            assert!(!command_matches_exe(
                r"C:\PickBar\pickbar.exe",
                r"C:\PickBar\pickbar.exe"
            ));
            // Trailing whitespace after the closing quote -> stale.
            assert!(!command_matches_exe(
                r#""C:\PickBar\pickbar.exe" "#,
                r"C:\PickBar\pickbar.exe"
            ));
            // Different executable -> stale.
            assert!(!command_matches_exe(
                r#""D:\Old\PickBar\pickbar.exe""#,
                exe
            ));
            // Extended-length prefix from current_exe() still matches.
            assert!(command_matches_exe(
                r#""C:\PickBar\pickbar.exe""#,
                r"\\?\C:\PickBar\pickbar.exe"
            ));
        }

        #[test]
        fn detects_startup_approved_enabled_and_disabled_bytes() {
            let enabled = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            assert!(!startup_approved_disabled(&enabled));
            let enabled_alt = [0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            assert!(!startup_approved_disabled(&enabled_alt));
            let disabled = [0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            assert!(startup_approved_disabled(&disabled));
            let disabled_odd = [0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            assert!(startup_approved_disabled(&disabled_odd));
            let mut with_timestamp = enabled;
            with_timestamp[8] = 0x42;
            assert!(startup_approved_disabled(&with_timestamp));
            assert!(!startup_approved_disabled(&[]));
            assert!(!startup_approved_disabled(&[0x02]));
            assert!(startup_approved_disabled(&[0x01]));
        }

        #[test]
        fn evaluates_all_windows_status_transitions() {
            let exe = r"C:\Program Files\PickBar\pickbar.exe";
            let canonical = r#""C:\Program Files\PickBar\pickbar.exe""#;
            let legacy = r"C:\Program Files\PickBar\pickbar.exe ";
            let enabled = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let disabled = [0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let mut disabled_ts = enabled;
            disabled_ts[5] = 0x01;

            assert_eq!(
                evaluate_windows_status(None, None, exe),
                AutostartStatus::Missing
            );
            // Missing Run value wins even when StartupApproved residue exists.
            assert_eq!(
                evaluate_windows_status(None, Some(&disabled), exe),
                AutostartStatus::Missing
            );
            assert_eq!(
                evaluate_windows_status(Some(canonical), None, exe),
                AutostartStatus::Enabled
            );
            assert_eq!(
                evaluate_windows_status(Some(canonical), Some(&enabled), exe),
                AutostartStatus::Enabled
            );
            assert_eq!(
                evaluate_windows_status(
                    Some(r#""c:\program files\pickbar\PICKBAR.EXE""#),
                    Some(&enabled),
                    exe
                ),
                AutostartStatus::Enabled
            );
            assert_eq!(
                evaluate_windows_status(Some(canonical), Some(&disabled), exe),
                AutostartStatus::DisabledBySystem
            );
            assert_eq!(
                evaluate_windows_status(Some(canonical), Some(&disabled_ts), exe),
                AutostartStatus::DisabledBySystem
            );
            // Legacy unquoted + trailing space is stale when nothing disabled it.
            assert_eq!(
                evaluate_windows_status(Some(legacy), None, exe),
                AutostartStatus::StalePath
            );
            // Critical: user disabled a legacy entry in Task Manager -> must stay
            // DisabledBySystem and never be auto-repaired/re-enabled.
            assert_eq!(
                evaluate_windows_status(Some(legacy), Some(&disabled), exe),
                AutostartStatus::DisabledBySystem
            );
            assert_eq!(
                evaluate_windows_status(
                    Some(r#""D:\Old\PickBar\pickbar.exe""#),
                    Some(&enabled),
                    exe
                ),
                AutostartStatus::StalePath
            );
            assert_eq!(
                evaluate_windows_status(
                    Some(r#""D:\Old\PickBar\pickbar.exe""#),
                    Some(&disabled),
                    exe
                ),
                AutostartStatus::DisabledBySystem
            );
            // Empty current_exe (resolution failure) cannot match -> stale.
            assert_eq!(
                evaluate_windows_status(Some(canonical), None, ""),
                AutostartStatus::StalePath
            );
        }
    }
}

// ---------------------------------------------------------------------------
// macOS (LaunchAgent plist, plain std::fs)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod platform {
    use super::AutostartStatus;
    use std::fs;
    use std::path::PathBuf;

    const LAUNCH_AGENT_LABEL: &str = "PickBar";

    fn plist_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        if home.is_empty() {
            return None;
        }
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("LaunchAgents")
                .join("PickBar.plist"),
        )
    }

    fn current_exe() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        let canonical = fs::canonicalize(&exe).unwrap_or(exe);
        Some(canonical.to_string_lossy().to_string())
    }

    fn escape_xml(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                other => out.push(other),
            }
        }
        out
    }

    fn unescape_xml(raw: &str) -> String {
        raw.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    }

    fn render_plist(exe: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>{label}</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{exe}</string>\n\
             \t</array>\n\
             \t<key>RunAtLoad</key>\n\
             \t<true/>\n\
             </dict>\n\
             </plist>\n",
            label = LAUNCH_AGENT_LABEL,
            exe = escape_xml(exe)
        )
    }

    fn extract_program_argument(plist: &str) -> Option<String> {
        let after_key = plist.split("<key>ProgramArguments</key>").nth(1)?;
        let after_array = after_key.split("<array>").nth(1)?;
        let inner = after_array.split("</array>").next()?;
        let start = inner.find("<string>")? + "<string>".len();
        let rest = &inner[start..];
        let end = rest.find("</string>")?;
        Some(unescape_xml(&rest[..end]))
    }

    fn plist_matches_exe(plist: &str, exe: &str) -> bool {
        extract_program_argument(plist)
            .map(|stored| stored == exe)
            .unwrap_or(false)
    }

    pub fn status() -> AutostartStatus {
        let Some(path) = plist_path() else {
            return AutostartStatus::Missing;
        };
        let Ok(content) = fs::read_to_string(&path) else {
            return AutostartStatus::Missing;
        };
        let Some(exe) = current_exe() else {
            return AutostartStatus::StalePath;
        };
        if plist_matches_exe(&content, &exe) {
            AutostartStatus::Enabled
        } else {
            AutostartStatus::StalePath
        }
    }

    pub fn enable() -> Result<(), String> {
        let path = plist_path()
            .ok_or_else(|| "无法读取 HOME 目录，无法设置开机自启动".to_string())?;
        let exe = current_exe()
            .ok_or_else(|| "无法获取当前程序路径，无法设置开机自启动".to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建 LaunchAgents 目录失败：{}", e))?;
        }
        fs::write(&path, render_plist(&exe))
            .map_err(|e| format!("写入开机自启动配置失败：{}", e))
    }

    pub fn disable() -> Result<(), String> {
        let Some(path) = plist_path() else {
            return Ok(());
        };
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("移除开机自启动配置失败：{}", e)),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn escapes_xml_special_characters() {
            assert_eq!(
                escape_xml(r#"A & B < C > "D" 'E'"#),
                "A &amp; B &lt; C &gt; &quot;D&quot; &apos;E&apos;"
            );
        }

        #[test]
        fn renders_launch_agent_plist_and_matches_exe() {
            let exe = "/Users/tester/Applications/PickBar.app/Contents/MacOS/pickbar";
            let plist = render_plist(exe);
            assert!(plist.contains("<key>Label</key>\n\t<string>PickBar</string>"));
            assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
            assert!(plist.contains(&format!("<string>{}</string>", exe)));
            assert!(plist_matches_exe(&plist, exe));
            assert!(!plist_matches_exe(&plist, "/Applications/Other.app/Contents/MacOS/pickbar"));
            assert!(!plist_matches_exe("not a plist", exe));
        }

        #[test]
        fn roundtrips_exe_path_with_xml_special_characters() {
            let exe = "/Users/tester/R&D <beta>/PickBar.app/Contents/MacOS/pickbar";
            let plist = render_plist(exe);
            assert!(plist.contains("R&amp;D &lt;beta&gt;"));
            assert!(plist_matches_exe(&plist, exe));
        }
    }
}

// ---------------------------------------------------------------------------
// Other platforms
// ---------------------------------------------------------------------------

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::AutostartStatus;

    pub fn status() -> AutostartStatus {
        AutostartStatus::Unsupported
    }

    pub fn enable() -> Result<(), String> {
        Err("当前平台暂不支持开机自动启动".to_string())
    }

    pub fn disable() -> Result<(), String> {
        Ok(())
    }
}
