//! Room for clips. A full disk is a problem for every program, so the last of it is left alone.
use std::path::Path;
use windows::{core::HSTRING, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};

/// Below this a warning is shown when a recording starts.
pub const LOW: u64 = 5_000_000_000;
/// No clip is written that would leave less than this.
pub const RESERVE: u64 = 1_000_000_000;

/// Bytes the user can still write where `folder` is or will be
pub fn free(folder: &Path) -> Option<u64> {
    let there = folder.ancestors().find(|p| p.exists())?;
    let mut free = 0;
    // SAFETY: the path ends with a zero and the number lives through the call.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_not_there_yet_has_the_room_of_its_parent() {
        assert!(free(&std::env::temp_dir().join("not/there")).is_some_and(|n| n > 0));
    }
}
