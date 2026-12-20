// SPDX-License-Identifier: GPL-3.0-or-later
//! Exact native process ownership and read-only presenter capabilities.
use std::{
    io,
    os::windows::io::{AsRawHandle, AsRawSocket, AsSocket, FromRawHandle, OwnedHandle},
    sync::Arc,
};
use trames_platform::local_net::UnixStream;
use windows_sys::Win32::{
    Foundation::*, Networking::WinSock::*, Security::*, System::Threading::*,
};
pub(super) fn created(handle: HANDLE) -> io::Result<u64> {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(creation.dwLowDateTime) | (u64::from(creation.dwHighDateTime) << 32))
}
pub(super) fn peer_pid(socket: &UnixStream) -> io::Result<u32> {
    let (mut pid, mut count) = (0u32, 0u32);
    if unsafe {
        WSAIoctl(
            socket.as_socket().as_raw_socket() as usize,
            SIO_AF_UNIX_GETPEERPID,
            std::ptr::null(),
            0,
            (&raw mut pid).cast(),
            4,
            &mut count,
            std::ptr::null_mut(),
            None,
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    if pid == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(pid)
}
fn user(process: HANDLE) -> io::Result<Vec<u64>> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            std::ptr::null_mut(),
            0,
            &mut size,
        );
    }
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut data = vec![0u64; (size as usize).div_ceil(8)];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(data)
}
pub(super) struct Process {
    pub handle: OwnedHandle,
    pub pid: u32,
    pub created: u64,
}
impl Process {
    pub fn peer(socket: &UnixStream, export: bool) -> io::Result<Arc<Self>> {
        let pid = peer_pid(socket)?;
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION
                    | PROCESS_SYNCHRONIZE
                    | if export { PROCESS_DUP_HANDLE } else { 0 },
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let birth = created(handle.as_raw_handle())?;
        let expected = user(unsafe { GetCurrentProcess() })?;
        let actual = user(handle.as_raw_handle())?;
        if unsafe {
            EqualSid(
                (*expected.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                (*actual.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            )
        } == 0
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } != WAIT_TIMEOUT {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(Arc::new(Self {
            handle,
            pid,
            created: birth,
        }))
    }
    pub fn presenter(self: &Arc<Self>) -> io::Result<Arc<Self>> {
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_DUP_HANDLE,
                0,
                self.pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // Upgrade only the retained authenticated object, never a recycled PID.
        if unsafe { CompareObjectHandles(self.handle.as_raw_handle(), handle.as_raw_handle()) } == 0
        {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(Arc::new(Self {
            handle,
            pid: self.pid,
            created: self.created,
        }))
    }
    pub fn export(
        self: &Arc<Self>,
        source: trames_platform::fd::BorrowedFd<'_>,
    ) -> io::Result<RemoteFile> {
        use trames_platform::fd::{AsRawFd, RawFd};
        let RawFd::File(source) = source.as_raw_fd() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        use windows_sys::Win32::Storage::FileSystem::*;
        let mut identity = FILE_ID_INFO::default();
        if unsafe {
            GetFileInformationByHandleEx(
                source as _,
                FileIdInfo,
                (&raw mut identity).cast(),
                std::mem::size_of_val(&identity) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut target = std::ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source as _,
                self.handle.as_raw_handle(),
                &mut target,
                GENERIC_READ,
                0,
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(RemoteFile {
            process: self.clone(),
            source_gpu: None,
            handle: target as usize,
            volume: identity.VolumeSerialNumber,
            identity: identity
                .FileId
                .Identifier
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }
    /// The frame's native owner retains source until validation/ack/disconnect.
    pub fn export_gpu(self: &Arc<Self>, source: usize) -> io::Result<RemoteFile> {
        let mut target = std::ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source as _,
                self.handle.as_raw_handle(),
                &mut target,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(RemoteFile {
            process: self.clone(),
            source_gpu: Some(source),
            handle: target as usize,
            volume: 0,
            identity: String::new(),
        })
    }
}
pub(super) struct RemoteFile {
    source_gpu: Option<usize>,
    process: Arc<Process>,
    pub handle: usize,
    pub volume: u64,
    pub identity: String,
}
impl RemoteFile {
    /// Verify the receiver's independent duplicate against the retained exact
    /// kernel object before importing it. Recycled numeric slots fail closed.
    pub fn validate_gpu(&self, received: usize) -> io::Result<()> {
        let source = self.source_gpu.ok_or(io::ErrorKind::InvalidInput)?;
        let mut local = std::ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                self.process.handle.as_raw_handle(),
                received as _,
                GetCurrentProcess(),
                &mut local,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let local = unsafe { OwnedHandle::from_raw_handle(local) };
        if unsafe { CompareObjectHandles(source as _, local.as_raw_handle()) } == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}
impl Drop for RemoteFile {
    fn drop(&mut self) {
        // The GUI only borrows this remote handle and creates its own duplicate.
        // It never closes/reuses this slot. Frame ack or disconnect retires the
        // exact retained process's original slot, including unsent packets.
        let mut local = std::ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                self.process.handle.as_raw_handle(),
                self.handle as _,
                GetCurrentProcess(),
                &mut local,
                0,
                0,
                DUPLICATE_CLOSE_SOURCE | DUPLICATE_SAME_ACCESS,
            )
        } != 0
        {
            drop(unsafe { OwnedHandle::from_raw_handle(local) });
        }
    }
}
pub(super) struct Ready(OwnedHandle);
impl Ready {
    pub fn create(name: &str) -> io::Result<Self> {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(Self(owned))
    }
    pub fn open(name: &str) -> io::Result<Self> {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        let handle = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }
    pub fn signal(&self) -> io::Result<()> {
        if unsafe { SetEvent(self.0.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub fn wait(&self, child: &std::process::Child) -> io::Result<()> {
        let handles = [self.0.as_raw_handle(), child.as_raw_handle()];
        // Large Docker stores can take longer than 30 seconds to replay.
        // Keep observing the child so an early boot failure still returns immediately.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 300_000) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
            value if value == WAIT_OBJECT_0 + 1 => {
                Err(io::Error::other("environment exited before readiness"))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// SSH-created processes can have a logon-SID-only default DACL. The same
/// account's desktop needs identity/query/wait access, never handle duplication,
/// VM access, termination or token adjustment. Preserve every existing ACE.
pub(super) fn publish_identity() -> io::Result<()> {
    use windows_sys::Win32::{
        Security::Authorization::*,
        Storage::FileSystem::{READ_CONTROL, WRITE_DAC},
    };
    unsafe fn grant(handle: HANDLE, sid: PSID, rights: u32) -> io::Result<()> {
        let mut old = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        let code = unsafe {
            GetSecurityInfo(
                handle,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        // A NULL DACL already grants access; never narrow a caller's policy here.
        if old.is_null() {
            unsafe {
                LocalFree(descriptor);
            }
            return Ok(());
        }
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: rights,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: sid.cast(),
            },
        };
        let mut acl = std::ptr::null_mut();
        let mut result = unsafe { SetEntriesInAclW(1, &entry, old, &mut acl) };
        if result == 0 {
            result = unsafe {
                SetSecurityInfo(
                    handle,
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    acl,
                    std::ptr::null(),
                )
            };
        }
        unsafe {
            if !acl.is_null() {
                LocalFree(acl.cast());
            }
            LocalFree(descriptor);
        }
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }
    let own = unsafe { GetCurrentProcess() };
    let identity = user(own)?;
    let sid = unsafe { (*identity.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    unsafe {
        grant(
            own,
            sid,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
        )?;
    }
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(own, TOKEN_QUERY | READ_CONTROL | WRITE_DAC, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    unsafe { grant(token.as_raw_handle(), sid, TOKEN_QUERY) }
}
