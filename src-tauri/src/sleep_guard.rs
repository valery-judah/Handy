//! Keeps the computer from going to sleep on its own while the transcription
//! server runs. Without this, a Mac sleeps seconds after its display turns off,
//! and other devices can't reach the server or record with its microphone until
//! someone wakes it. The display can still turn off.
//!
//! Only macOS is covered for now. On other platforms `SleepGuard::acquire`
//! returns `None` and the computer follows its own sleep settings.

/// Holds the request to stay awake. Dropping it lets the computer sleep again.
pub struct SleepGuard {
    /// Held only so its `Drop` releases the request.
    _inner: imp::Guard,
}

impl SleepGuard {
    /// Asks the system not to sleep while idle. `reason` is what tools such as
    /// `pmset -g assertions` show. Returns `None` if the system refused or the
    /// platform isn't supported.
    pub fn acquire(reason: &str) -> Option<Self> {
        imp::Guard::acquire(reason).map(|inner| Self { _inner: inner })
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void, CString};

    use log::warn;

    type CfStringRef = *const c_void;
    type IoPmAssertionId = u32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    /// `kIOPMAssertionLevelOn`.
    const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;
    /// `kIOPMAssertPreventUserIdleSystemSleep`: the system stays awake, the
    /// display may still sleep. The same request `caffeinate -i` makes.
    const PREVENT_USER_IDLE_SYSTEM_SLEEP: &str = "PreventUserIdleSystemSleep";

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> CfStringRef;
        fn CFRelease(value: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: CfStringRef,
            level: u32,
            name: CfStringRef,
            assertion_id: *mut IoPmAssertionId,
        ) -> i32;
        fn IOPMAssertionRelease(assertion_id: IoPmAssertionId) -> i32;
    }

    /// An owned CFString, released on drop.
    struct CfString(CfStringRef);

    impl CfString {
        fn new(text: &str) -> Option<Self> {
            let text = CString::new(text).ok()?;
            // SAFETY: `text` is a valid NUL-terminated UTF-8 string that
            // outlives the call; a null allocator means the default one.
            let string = unsafe {
                CFStringCreateWithCString(
                    std::ptr::null(),
                    text.as_ptr(),
                    K_CF_STRING_ENCODING_UTF8,
                )
            };
            (!string.is_null()).then_some(Self(string))
        }
    }

    impl Drop for CfString {
        fn drop(&mut self) {
            // SAFETY: CFStringCreateWithCString returned this retained,
            // non-null reference, so this balances that ownership.
            unsafe { CFRelease(self.0) };
        }
    }

    pub struct Guard(IoPmAssertionId);

    impl Guard {
        pub fn acquire(reason: &str) -> Option<Self> {
            let assertion_type = CfString::new(PREVENT_USER_IDLE_SYSTEM_SLEEP)?;
            let name = CfString::new(reason)?;
            let mut id: IoPmAssertionId = 0;
            // SAFETY: both strings are valid CFStrings for the duration of the
            // call, and `id` is a valid place to write the assertion ID.
            let result = unsafe {
                IOPMAssertionCreateWithName(
                    assertion_type.0,
                    K_IOPM_ASSERTION_LEVEL_ON,
                    name.0,
                    &mut id,
                )
            };
            if result != 0 {
                warn!("macOS refused to keep the computer awake (IOReturn {result:#x})");
                return None;
            }
            Some(Self(id))
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the ID came from a successful IOPMAssertionCreateWithName
            // and is released only here, once.
            let result = unsafe { IOPMAssertionRelease(self.0) };
            if result != 0 {
                warn!("Couldn't release the stay-awake request (IOReturn {result:#x})");
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct Guard;

    impl Guard {
        pub fn acquire(_reason: &str) -> Option<Self> {
            None
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::SleepGuard;
    use std::process::Command;

    fn assertions() -> String {
        let output = Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
            .expect("pmset runs");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn holds_the_request_until_dropped() {
        let reason = format!("Handy sleep guard test {}", std::process::id());
        let guard = SleepGuard::acquire(&reason).expect("macOS grants the request");
        let held = assertions();
        assert!(
            held.contains(&format!("PreventUserIdleSystemSleep named: \"{reason}\"")),
            "assertion missing from pmset output:\n{held}"
        );
        drop(guard);
        assert!(
            !assertions().contains(&reason),
            "assertion still held after drop"
        );
    }
}
