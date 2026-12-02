//! Making Glance the default app for file types.
//!
//! macOS keeps one default app per file type. This asks Launch Services to
//! make it Glance, and remembers which app had the job before so the change
//! can be undone — the system has no way to simply "unset" a default.
//!
//! It only works from the app bundle: a bare binary has no bundle identifier
//! for Launch Services to point at.

use std::path::PathBuf;

/// A row in the File Types panel: some formats that are switched together.
pub struct Group {
    pub label: &'static str,
    pub extensions: &'static [&'static str],
    /// Whether Preview can open these, making it a sensible app to hand them
    /// back to when no earlier default was recorded.
    preview_opens: bool,
}

pub const GROUPS: &[Group] = &[
    group("JPEG", &["jpg", "jpeg"], true),
    group("PNG", &["png"], true),
    group("GIF", &["gif"], true),
    group("WebP", &["webp"], true),
    group("HEIC", &["heic", "heif"], true),
    group("AVIF", &["avif"], true),
    group("TIFF", &["tif", "tiff"], true),
    group("BMP", &["bmp"], true),
    group(
        "Other images",
        &[
            "ico", "tga", "qoi", "hdr", "exr", "pnm", "pbm", "pgm", "ppm", "dds", "ff",
        ],
        false,
    ),
    group("Comics", &["cbz", "cbr"], false),
];

const fn group(
    label: &'static str,
    extensions: &'static [&'static str],
    preview_opens: bool,
) -> Group {
    Group {
        label,
        extensions,
        preview_opens,
    }
}

/// How a group stands right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Glance is the default for every format in the group.
    pub ours: bool,
    /// The name of the app that opens the group's first format, if any.
    pub current: Option<String>,
}

/// Whether defaults can be changed: on macOS, running as an app bundle.
pub fn available() -> bool {
    sys::bundle_id().is_some()
}

pub fn status(group: &Group) -> Status {
    let Some(me) = sys::bundle_id() else {
        return Status::default();
    };
    let handlers: Vec<Option<String>> = group.extensions.iter().map(|e| sys::handler(e)).collect();
    let is_me = |handler: &Option<String>| {
        handler
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&me))
    };
    Status {
        ours: handlers.iter().all(is_me),
        current: handlers
            .first()
            .cloned()
            .flatten()
            .map(|id| sys::app_name(&id).unwrap_or(id)),
    }
}

/// Make Glance the default for a group, or give the group back to whatever
/// opened it before. Returns false if any format could not be changed.
pub fn set(group: &Group, on: bool) -> bool {
    let Some(me) = sys::bundle_id() else {
        return false;
    };
    let mut previous = Previous::load();
    let mut all_ok = true;
    for &extension in group.extensions {
        let current = sys::handler(extension);
        let is_me = current
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&me));
        let target = if on {
            // Remember who to hand it back to.
            if let Some(current) = current.filter(|_| !is_me) {
                previous.set(extension, &current);
            }
            Some(me.clone())
        } else {
            // Not conditional on Glance being the default right now: the
            // system applies changes with a delay, so what we just read may
            // be out of date.
            previous
                .get(extension)
                .or_else(|| group.preview_opens.then(|| PREVIEW.to_owned()))
        };
        all_ok &= match target {
            Some(app) => sys::set_handler(extension, &app),
            None => false, // nothing known to hand it back to
        };
    }
    previous.save();
    all_ok
}

const PREVIEW: &str = "com.apple.Preview";

/// The app that opened each extension before Glance took over.
#[derive(Debug, Default, PartialEq)]
struct Previous(Vec<(String, String)>);

impl Previous {
    fn path() -> Option<PathBuf> {
        Some(crate::settings::dir()?.join("previous-apps.conf"))
    }

    fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.serialize());
    }

    fn parse(text: &str) -> Self {
        Self(
            text.lines()
                .filter_map(|line| line.split_once('\t'))
                .map(|(extension, app)| (extension.to_owned(), app.to_owned()))
                .collect(),
        )
    }

    fn serialize(&self) -> String {
        self.0
            .iter()
            .map(|(extension, app)| format!("{extension}\t{app}\n"))
            .collect()
    }

    fn get(&self, extension: &str) -> Option<String> {
        let entry = self.0.iter().find(|(e, _)| e == extension)?;
        Some(entry.1.clone())
    }

    fn set(&mut self, extension: &str, app: &str) {
        self.0.retain(|(e, _)| e != extension);
        self.0.push((extension.to_owned(), app.to_owned()));
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    pub fn bundle_id() -> Option<String> {
        None
    }
    pub fn handler(_extension: &str) -> Option<String> {
        None
    }
    pub fn set_handler(_extension: &str, _app: &str) -> bool {
        false
    }
    pub fn app_name(_bundle_id: &str) -> Option<String> {
        None
    }
}

/// Launch Services, through its C interface.
#[cfg(target_os = "macos")]
mod sys {
    #![allow(non_upper_case_globals)]

    use std::ffi::{c_char, c_void};
    use std::ptr::null;

    type Ref = *const c_void;

    const kCFStringEncodingUTF8: u32 = 0x0800_0100;
    const kLSRolesAll: u32 = 0xFFFF_FFFF;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: Ref);
        fn CFBundleGetMainBundle() -> Ref;
        fn CFBundleGetIdentifier(bundle: Ref) -> Ref;
        fn CFStringCreateWithBytes(
            allocator: Ref,
            bytes: *const u8,
            length: isize,
            encoding: u32,
            is_external: u8,
        ) -> Ref;
        fn CFStringGetLength(string: Ref) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFURLCopyLastPathComponent(url: Ref) -> Ref;
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        static kUTTagClassFilenameExtension: Ref;
        fn UTTypeCreatePreferredIdentifierForTag(class: Ref, tag: Ref, conforming_to: Ref) -> Ref;
        fn LSCopyDefaultRoleHandlerForContentType(content_type: Ref, roles: u32) -> Ref;
        fn LSSetDefaultRoleHandlerForContentType(
            content_type: Ref,
            roles: u32,
            handler: Ref,
        ) -> i32;
        fn LSCopyApplicationURLsForBundleIdentifier(bundle_id: Ref, error: *mut Ref) -> Ref;
    }

    /// An owned Core Foundation object, released on drop.
    struct Owned(Ref);

    impl Owned {
        fn new(object: Ref) -> Option<Self> {
            if object.is_null() {
                None
            } else {
                Some(Self(object))
            }
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a non-null object we hold a +1 reference to.
            unsafe { CFRelease(self.0) }
        }
    }

    fn cf_string(text: &str) -> Option<Owned> {
        // SAFETY: the pointer and length describe `text`, which is valid UTF-8.
        Owned::new(unsafe {
            CFStringCreateWithBytes(
                null(),
                text.as_ptr(),
                text.len() as isize,
                kCFStringEncodingUTF8,
                0,
            )
        })
    }

    /// Copy a `CFString` we don't own into a Rust string.
    fn to_string(string: Ref) -> Option<String> {
        if string.is_null() {
            return None;
        }
        // SAFETY: `string` is a live CFString, and the buffer is as large as
        // CoreFoundation says the UTF-8 form (plus terminator) can be.
        unsafe {
            let length = CFStringGetLength(string);
            let size = CFStringGetMaximumSizeForEncoding(length, kCFStringEncodingUTF8) + 1;
            let mut buffer = vec![0u8; size as usize];
            if CFStringGetCString(
                string,
                buffer.as_mut_ptr().cast(),
                size,
                kCFStringEncodingUTF8,
            ) == 0
            {
                return None;
            }
            let end = buffer.iter().position(|b| *b == 0)?;
            buffer.truncate(end);
            String::from_utf8(buffer).ok()
        }
    }

    /// The system's type identifier for a file extension.
    fn content_type(extension: &str) -> Option<Owned> {
        let tag = cf_string(extension)?;
        // SAFETY: both arguments are live CFStrings; the third may be null.
        Owned::new(unsafe {
            UTTypeCreatePreferredIdentifierForTag(kUTTagClassFilenameExtension, tag.0, null())
        })
    }

    /// This app's bundle identifier, if it is running from a bundle.
    pub fn bundle_id() -> Option<String> {
        // SAFETY: both calls follow the "get" rule, so nothing is released.
        to_string(unsafe { CFBundleGetIdentifier(CFBundleGetMainBundle()) })
    }

    /// The bundle identifier of the app that opens files with `extension`.
    pub fn handler(extension: &str) -> Option<String> {
        let content_type = content_type(extension)?;
        // SAFETY: `content_type` is a live CFString.
        let handler = Owned::new(unsafe {
            LSCopyDefaultRoleHandlerForContentType(content_type.0, kLSRolesAll)
        })?;
        to_string(handler.0)
    }

    pub fn set_handler(extension: &str, app: &str) -> bool {
        let (Some(content_type), Some(app)) = (content_type(extension), cf_string(app)) else {
            return false;
        };
        // SAFETY: both arguments are live CFStrings.
        unsafe { LSSetDefaultRoleHandlerForContentType(content_type.0, kLSRolesAll, app.0) == 0 }
    }

    /// An app's name as Finder shows it, from its bundle identifier.
    pub fn app_name(bundle_id: &str) -> Option<String> {
        let id = cf_string(bundle_id)?;
        // SAFETY: `id` is a live CFString; a null error pointer is allowed.
        // The array owns its URLs, so only the array and the copied name
        // are released.
        unsafe {
            let urls = Owned::new(LSCopyApplicationURLsForBundleIdentifier(
                id.0,
                std::ptr::null_mut(),
            ))?;
            if CFArrayGetCount(urls.0) == 0 {
                return None;
            }
            let name = Owned::new(CFURLCopyLastPathComponent(CFArrayGetValueAtIndex(
                urls.0, 0,
            )))?;
            let name = to_string(name.0)?;
            Some(name.strip_suffix(".app").unwrap_or(&name).to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_apps_round_trip() {
        let mut previous = Previous::default();
        previous.set("png", "com.apple.Preview");
        previous.set("cbz", "com.example.Reader");
        previous.set("png", "com.example.Other"); // replaces, doesn't duplicate
        let restored = Previous::parse(&previous.serialize());
        assert_eq!(restored, previous);
        assert_eq!(restored.get("png").as_deref(), Some("com.example.Other"));
        assert_eq!(restored.get("gif"), None);
    }

    #[test]
    fn every_supported_format_is_in_exactly_one_group() {
        let mut grouped: Vec<&str> = GROUPS.iter().flat_map(|g| g.extensions).copied().collect();
        let total = grouped.len();
        grouped.sort_unstable();
        grouped.dedup();
        assert_eq!(grouped.len(), total, "an extension is listed twice");

        let mut supported: Vec<&str> = crate::EXTENSIONS
            .iter()
            .chain(crate::archive::EXTENSIONS)
            .copied()
            .collect();
        supported.sort_unstable();
        assert_eq!(grouped, supported);
    }

    #[test]
    fn nothing_changes_outside_an_app_bundle() {
        // Test binaries aren't bundles, so this must be inert.
        assert!(!available());
        assert!(!set(&GROUPS[0], true));
        assert_eq!(status(&GROUPS[0]), Status::default());
    }
}
