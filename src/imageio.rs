//! Decoding through macOS's ImageIO framework.
//!
//! This covers the formats the `image` crate can't read without extra system
//! libraries — HEIC/HEIF and AVIF above all — using the decoders that ship with
//! the OS. Pixels are colour-managed to sRGB and EXIF orientation is applied.

#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::ptr::null;

type Ref = *const c_void;

#[repr(C)]
struct Opaque {
    _private: [u8; 0],
}

#[repr(C)]
struct CGRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

const kCFNumberSInt32Type: isize = 3;
const kCGImageAlphaPremultipliedLast: u32 = 1;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: Opaque;
    static kCFTypeDictionaryValueCallBacks: Opaque;

    fn CFRelease(cf: Ref);
    fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
    fn CFNumberCreate(allocator: Ref, number_type: isize, value: *const c_void) -> Ref;
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: *const Opaque,
        value_callbacks: *const Opaque,
    ) -> Ref;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceCreateThumbnailWithTransform: Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;

    fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
    fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: Ref;

    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGColorSpaceCreateWithName(name: Ref) -> Ref;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Ref,
        bitmap_info: u32,
    ) -> Ref;
    fn CGContextDrawImage(context: Ref, rect: CGRect, image: Ref);
}

/// An owned Core Foundation object, released on drop.
struct Owned(Ref);

impl Owned {
    fn new(object: Ref) -> Option<Self> {
        // Not `then_some`: that would build (and then drop, releasing) a null guard.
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

pub struct Pixels {
    /// Premultiplied RGBA8 in sRGB, row-major from the top-left.
    pub rgba: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Size of the image in the file, after orientation. The pixel buffer is
    /// smaller than this when the image exceeds `max_side`.
    pub full_size: [u32; 2],
}

/// Decode the first image in `bytes`, scaled down to fit `max_side` if needed.
pub fn decode(bytes: &[u8], max_side: u32) -> Option<Pixels> {
    let max_side = max_side.min(i32::MAX as u32) as i32;

    // SAFETY: every pointer handed to these calls is either null (where the API
    // allows it), a live object owned by an `Owned` guard, or a framework
    // constant. Buffers outlive the calls that borrow them.
    unsafe {
        let data = Owned::new(CFDataCreate(null(), bytes.as_ptr(), bytes.len() as isize))?;
        let source = Owned::new(CGImageSourceCreateWithData(data.0, null()))?;

        // The full image is decoded lazily, so this is a cheap way to learn its size.
        let full = Owned::new(CGImageSourceCreateImageAtIndex(source.0, 0, null()))?;
        let (full_w, full_h) = (CGImageGetWidth(full.0), CGImageGetHeight(full.0));

        // "Thumbnail" here is just ImageIO's decode path that applies the EXIF
        // orientation and caps the size; it never upscales.
        let limit = Owned::new(CFNumberCreate(
            null(),
            kCFNumberSInt32Type,
            (&raw const max_side).cast(),
        ))?;
        let keys = [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ];
        let values = [kCFBooleanTrue, kCFBooleanTrue, limit.0];
        let options = Owned::new(CFDictionaryCreate(
            null(),
            keys.as_ptr(),
            values.as_ptr(),
            keys.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ))?;
        let image = Owned::new(CGImageSourceCreateThumbnailAtIndex(source.0, 0, options.0))?;

        let (width, height) = (CGImageGetWidth(image.0), CGImageGetHeight(image.0));
        if width == 0 || height == 0 {
            return None;
        }
        // Orientation may have swapped the axes relative to the stored image.
        let transposed = (width > height) != (full_w > full_h);
        let full_size = if transposed {
            [full_h as u32, full_w as u32]
        } else {
            [full_w as u32, full_h as u32]
        };

        let mut rgba = vec![0u8; width.checked_mul(height)?.checked_mul(4)?];
        let space = Owned::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB))?;
        let context = Owned::new(CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            space.0,
            kCGImageAlphaPremultipliedLast,
        ))?;
        let rect = CGRect {
            x: 0.0,
            y: 0.0,
            width: width as f64,
            height: height as f64,
        };
        CGContextDrawImage(context.0, rect, image.0);
        drop(context);

        Some(Pixels {
            rgba,
            width,
            height,
            full_size,
        })
    }
}
