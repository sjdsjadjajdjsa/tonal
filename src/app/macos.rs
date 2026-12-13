//! macOS-only touches that winit doesn't offer.

/// Puts `png` in the Dock as the app's icon while Tonal runs, or Tonal.app's own
/// icon back when `png` is None.
pub fn set_dock_icon(png: Option<&'static [u8]>) {
    use objc2::{
        msg_send,
        runtime::{AnyClass, AnyObject},
    };
    let (Some(app), Some(data), Some(image)) = (
        AnyClass::get(c"NSApplication"),
        AnyClass::get(c"NSData"),
        AnyClass::get(c"NSImage"),
    ) else {
        return;
    };
    // A pool, as this can run before the event loop has one for the NSData.
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: called on the main thread; these are AppKit and Foundation methods with
        // these signatures, and `bytes` outlives the call that copies it.
        unsafe {
            let app: *mut AnyObject = msg_send![app, sharedApplication];
            if app.is_null() {
                return;
            }
            let icon: *mut AnyObject = match png {
                Some(bytes) => {
                    let data: *mut AnyObject = msg_send![data, dataWithBytes: bytes.as_ptr().cast::<std::ffi::c_void>(), length: bytes.len()];
                    if data.is_null() {
                        return;
                    }
                    let made: *mut AnyObject = msg_send![image, alloc];
                    let made: *mut AnyObject = msg_send![made, initWithData: data];
                    made
                }
                None => std::ptr::null_mut(),
            };
            let _: () = msg_send![app, setApplicationIconImage: icon];
            if !icon.is_null() {
                let _: () = msg_send![icon, release];
            }
        }
    });
}
