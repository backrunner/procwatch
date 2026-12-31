use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};

/// Run before starting any child. CreateProcess can inherit the caller's
/// original pipes even when Command redirects the child's own stdio. A
/// long-lived app or daemon would then keep the caller waiting for EOF.
pub fn isolate_stdio_pipes() -> io::Result<()> {
    isolate_pipe(&io::stdin())?;
    isolate_pipe(&io::stdout())?;
    isolate_pipe(&io::stderr())
}

fn isolate_pipe(stream: &impl AsRawHandle) -> io::Result<()> {
    let handle = stream.as_raw_handle();
    // SAFETY: stream keeps the handle alive. Only the inheritance bit on
    // this process's pipe handle changes. Explicit stdio copies still work.
    unsafe {
        if !handle.is_null()
            && GetFileType(handle) == FILE_TYPE_PIPE
            && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::GetHandleInformation;

    #[test]
    fn redirected_pipe_no_longer_inheritable() {
        let (_reader, writer) = io::pipe().unwrap();
        let handle = writer.as_raw_handle();
        let mut flags = 0;
        // SAFETY: writer owns the handle throughout the test and flags is writable.
        unsafe {
            assert_ne!(
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT),
                0
            );
            isolate_pipe(&writer).unwrap();
            assert_ne!(GetHandleInformation(handle, &mut flags), 0);
        }
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }
}
