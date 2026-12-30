//! Hand a validated, normalized HTTP(S) URL to the default browser.
//! Report only the launch result, never the URL or command output.

#[cfg(target_os = "macos")]
pub(super) fn open(url: &str) -> Result<(), String> {
    open_with_workspace(url, |url| {
        // SAFETY: NSWorkspace supports opening URLs from a background thread.
        // Both the shared workspace and the NSURL live through this call.
        unsafe { objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(url) }
    })
}

#[cfg(target_os = "macos")]
fn open_with_workspace(
    url: &str,
    launch: impl FnOnce(&objc2_foundation::NSURL) -> bool,
) -> Result<(), String> {
    use objc2_foundation::{NSString, NSURL};

    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("Invalid browser URL")?;
        if launch(&url) {
            Ok(())
        } else {
            Err("NSWorkspace rejected the request".into())
        }
    })
}

#[cfg(windows)]
pub(super) fn open(url: &str) -> Result<(), String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    // SAFETY: the verb and URL are live, NUL-terminated UTF-16 strings.
    // Pass the URL as the target, with no command line or shell interpreter.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            windows_sys::w!("open"),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    shell_result(result as isize)
}

#[cfg(any(windows, test))]
fn shell_result(code: isize) -> Result<(), String> {
    if code > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW error {code}"))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn open(url: &str) -> Result<(), String> {
    let status = xdg_command(url)
        .status()
        .map_err(|error| format!("xdg-open: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdg-open: {status}"))
    }
}

#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn xdg_command(url: &str) -> std::process::Command {
    use std::process::{Command, Stdio};

    let mut command = Command::new("xdg-open");
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.test/a%20b?q=1&token=private#fragment";

    #[cfg(target_os = "macos")]
    #[test]
    fn workspace_receives_the_full_url_but_errors_omit_it() {
        let error = open_with_workspace(URL, |url| {
            assert_eq!(url.absoluteString().unwrap().to_string(), URL);
            false
        })
        .unwrap_err();
        assert!(!error.contains("private"));
        assert!(open_with_workspace(URL, |_| true).is_ok());
    }

    #[test]
    fn shell_execute_success_starts_above_32() {
        assert!(shell_result(0).is_err());
        assert!(shell_result(32).is_err());
        assert!(shell_result(33).is_ok());
    }

    #[test]
    fn xdg_open_receives_one_literal_argument() {
        let command = xdg_command(URL);
        assert_eq!(command.get_program(), "xdg-open");
        assert!(command.get_args().eq([URL]));
    }
}
