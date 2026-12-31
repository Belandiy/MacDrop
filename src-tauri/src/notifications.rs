use std::ffi::{CString, c_char};

unsafe extern "C" {
    fn macdrop_enable_notifications();
    fn macdrop_notify(title: *const c_char, body: *const c_char);
}

pub fn enable() {
    // The native implementation schedules authorization on the main queue.
    unsafe { macdrop_enable_notifications() }
}

pub fn show(title: &str, body: &str) {
    let (Ok(title), Ok(body)) = (CString::new(title), CString::new(body)) else {
        return;
    };
    // Both strings are copied into NSString before this call returns.
    unsafe { macdrop_notify(title.as_ptr(), body.as_ptr()) }
}
