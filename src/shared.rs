//! Named memory of the mixer, for reading.
//!
//! The mixer shares memory with its Remote API programs, its audio callback programs and its insert
//! driver. The deck looks at some words there: the memory is opened for reading only and closed again
//! after each look, nothing is created, written or waited for.

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};

use crate::embed;

/// The memory of an audio callback program and that of the insert driver are laid out alike: this word
/// first while the mixer runs, and at `CLIENT` a number that is not 0 while a program is connected.
const ALIVE: u32 = 0xFE25_D632;
pub const CLIENT: usize = 0x64;

/// The mixer's own memory may be looked at: never in a test, nor inside a host that is not the mixer.
pub fn live() -> bool {
    !testing() && (!embed::loaded() || unsafe { embed::measured_host() }) && std::env::var_os("PD_NO_LINK").is_none()
}

/// A test reads its own memory, and only what the environment names.
pub fn testing() -> bool {
    embed::testing() || cfg!(test)
}

/// Whether a program is connected to the memory of this name. None when that cannot be told.
pub fn client(name: &str) -> Option<bool> {
    let v = View::open(name, CLIENT + 4).ok()?;
    Some(v.word(0) == ALIVE && v.word(CLIENT) != 0)
}

/// Shared memory of another program.
pub struct View(HANDLE, *const u8, usize);

impl View {
    pub fn open(name: &str, bytes: usize) -> windows::core::Result<View> {
        unsafe {
            let map = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name))?;
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, bytes);
            if view.Value.is_null() {
                let error = windows::core::Error::from_win32();
                let _ = CloseHandle(map);
                return Err(error);
            }
            Ok(View(map, view.Value as *const u8, bytes))
        }
    }

    pub fn word(&self, at: usize) -> u32 {
        assert!(at + 4 <= self.2 && at % 4 == 0);
        unsafe { std::ptr::read_volatile(self.1.add(at) as *const u32) }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.1 as *mut _ });
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, PAGE_READWRITE};

    #[test]
    fn a_connected_program() {
        let name = "PotatoDeckSharedUnitTest";
        assert_eq!(client(name), None);
        assert!(View::open(name, 0x1000).is_err());
        // A test never looks at the mixer's own memory.
        assert!(!live());
        unsafe {
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, 0x280, w!("PotatoDeckSharedUnitTest")).unwrap();
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, 0);
            let put = |offset: usize, v: u32| (view.Value as *mut u8).add(offset).cast::<u32>().write_volatile(v);
            assert_eq!(client(name), Some(false));
            put(CLIENT, 1);
            assert_eq!(client(name), Some(false));
            put(0, ALIVE);
            assert_eq!(client(name), Some(true));
            put(CLIENT, 0);
            assert_eq!(client(name), Some(false));
            let _ = UnmapViewOfFile(view);
            let _ = CloseHandle(section);
        }
        assert_eq!(client(name), None);
    }
}
