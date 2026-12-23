//! Only one main process per user session.
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE},
        System::Threading::CreateMutexW,
    },
};

pub struct Single(HANDLE);

impl Single {
    /// `None` when another process already holds the name.
    pub fn acquire(name: &str) -> windows::core::Result<Option<Self>> {
        // SAFETY: the name outlives the call, and GetLastError is read right after it on the same thread.
        unsafe {
            let h = CreateMutexW(None, false, &HSTRING::from(format!("Local\\{name}")))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return Ok(None);
            }
            Ok(Some(Self(h)))
        }
    }
}

impl Drop for Single {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_is_refused_until_the_first_is_gone() {
        let name = format!("rustysteel-test-{}", std::process::id());
        let first = Single::acquire(&name).unwrap();
        assert!(first.is_some());
        assert!(Single::acquire(&name).unwrap().is_none());
        drop(first);
        assert!(Single::acquire(&name).unwrap().is_some());
    }
}
