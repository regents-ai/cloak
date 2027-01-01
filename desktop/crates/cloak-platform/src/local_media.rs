//! Native on-device local media helpers for Chat attachments:
//! - Image decoding (including HEIC/HEIF/TIFF via macOS `ImageIO`), bounded JPEG transcoding,
//!   and on-device `Vision.framework` text recognition (`VNRecognizeTextRequest`).
//! - Sparse PDF page rendering (`CoreGraphics` `CGPDFDocument`) + on-device `Vision` OCR.
//! - Read-only audio extraction to 16 kHz mono PCM WAV via macOS `/usr/bin/afconvert` for
//!   on-device speech transcription (original files are never modified; zero network access).

use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Decoded image metadata, optional JPEG payload (for HEIC/HEIF/TIFF transcoding), and OCR text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedLocalImage {
    pub width: u32,
    pub height: u32,
    pub jpeg_bytes: Option<Vec<u8>>,
    pub ocr_text: Option<String>,
}

/// Per-page on-device OCR output for sparse PDF pages (0-indexed page numbers).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfOcrOutput {
    pub pages: Vec<(usize, String)>,
    pub failed_pages: Vec<usize>,
    pub unavailable_reason: Option<String>,
    pub cancelled: bool,
}

/// Decodes an image strictly on this device, optionally transcoding to bounded JPEG (for vision
/// models consuming HEIC/HEIF/TIFF) and running on-device OCR when supported by the OS.
pub fn decode_and_ocr_image(
    ext: &str,
    bytes: &[u8],
    transcode_to_jpeg: bool,
    cancel: &AtomicBool,
) -> Result<DecodedLocalImage, String> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::decode_and_ocr_image(ext, bytes, transcode_to_jpeg, cancel)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (ext, bytes, transcode_to_jpeg, cancel);
        Err("On-device ImageIO/Vision decoding is available on macOS.".into())
    }
}

/// Renders and runs on-device OCR on the requested 0-based PDF pages.
pub fn ocr_pdf_pages(bytes: &[u8], page_indices: &[usize], cancel: &AtomicBool) -> PdfOcrOutput {
    #[cfg(target_os = "macos")]
    {
        macos_impl::ocr_pdf_pages(bytes, page_indices, cancel)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (bytes, cancel);
        PdfOcrOutput {
            pages: Vec::new(),
            failed_pages: page_indices.to_vec(),
            unavailable_reason: Some(
                "On-device PDF OCR is currently available on macOS only.".into(),
            ),
            cancelled: false,
        }
    }
}

/// Converts a local audio or video file's audio track read-only into a 16 kHz mono 16-bit PCM WAV
/// at `dst_wav_path` on macOS using `/usr/bin/afconvert`. Respects `cancel` and leaves `src_path`
/// untouched.
pub fn convert_media_to_wav_macos(
    src_path: &Path,
    dst_wav_path: &Path,
    cancel: &AtomicBool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::convert_media_to_wav(src_path, dst_wav_path, cancel)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (src_path, dst_wav_path, cancel);
        Err("Local media audio extraction via afconvert is available on macOS only.".into())
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{DecodedLocalImage, PdfOcrOutput};
    use crate::macos::cf::{CfRef, CfStr, kCFAllocatorDefault};
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    type CFRef = *const c_void;

    const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
    const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
    const MAX_VISION_EDGE: usize = 1_600;
    const MAX_VISION_JPEG_BYTES: usize = 1_500_000;
    const MAX_PDF_RENDER_EDGE: f64 = 1_280.0;
    const K_CF_NUMBER_SINT64: isize = 4;
    const K_CF_NUMBER_FLOAT64: isize = 6;
    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    const K_CG_INTERPOLATION_HIGH: i32 = 3;
    const K_CG_PDF_MEDIA_BOX: i32 = 0;
    const RTLD_LAZY: c_int = 0x1;
    const AFCONVERT_TIMEOUT: Duration = Duration::from_secs(30);

    #[cfg(target_arch = "aarch64")]
    type ObjcBool = bool;
    #[cfg(not(target_arch = "aarch64"))]
    type ObjcBool = i8;

    #[repr(C)]
    struct OpaqueCallBacks([u8; 0]);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect([f64; 4]);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGAffineTransform([f64; 6]);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanFalse: CFRef;
        static kCFTypeDictionaryKeyCallBacks: OpaqueCallBacks;
        static kCFTypeDictionaryValueCallBacks: OpaqueCallBacks;
        fn CFDataCreate(allocator: CFRef, bytes: *const u8, length: isize) -> CFRef;
        fn CFDataCreateMutable(allocator: CFRef, capacity: isize) -> *mut c_void;
        fn CFDataGetLength(the_data: CFRef) -> isize;
        fn CFDataGetBytePtr(the_data: CFRef) -> *const u8;
        fn CFDictionaryCreate(
            allocator: CFRef,
            keys: *const CFRef,
            values: *const CFRef,
            num_values: isize,
            key_callbacks: *const OpaqueCallBacks,
            value_callbacks: *const OpaqueCallBacks,
        ) -> CFRef;
        fn CFDictionaryGetValue(the_dict: CFRef, key: CFRef) -> CFRef;
        fn CFNumberCreate(allocator: CFRef, the_type: isize, value_ptr: *const c_void) -> CFRef;
        fn CFNumberGetValue(number: CFRef, the_type: isize, value_ptr: *mut c_void) -> u8;
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImagePropertyPixelWidth: CFRef;
        static kCGImagePropertyPixelHeight: CFRef;
        static kCGImageSourceShouldCache: CFRef;
        static kCGImageDestinationLossyCompressionQuality: CFRef;
        fn CGImageSourceCreateWithData(data: CFRef, options: CFRef) -> CFRef;
        fn CGImageSourceCopyPropertiesAtIndex(isrc: CFRef, index: usize, options: CFRef) -> CFRef;
        fn CGImageSourceCreateImageAtIndex(
            isrc: CFRef,
            index: usize,
            options: CFRef,
        ) -> *mut c_void;
        fn CGImageDestinationCreateWithData(
            data: *mut c_void,
            uti: CFRef,
            count: usize,
            options: CFRef,
        ) -> *mut c_void;
        fn CGImageDestinationAddImage(idst: *mut c_void, image: *mut c_void, properties: CFRef);
        fn CGImageDestinationFinalize(idst: *mut c_void) -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetWidth(image: *mut c_void) -> usize;
        fn CGImageGetHeight(image: *mut c_void) -> usize;
        fn CGImageRelease(image: *mut c_void);
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextRelease(ctx: *mut c_void);
        fn CGContextSetInterpolationQuality(ctx: *mut c_void, quality: i32);
        fn CGContextSetRGBFillColor(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(ctx: *mut c_void, rect: CGRect);
        fn CGContextDrawImage(ctx: *mut c_void, rect: CGRect, image: *mut c_void);
        fn CGContextConcatCTM(ctx: *mut c_void, transform: CGAffineTransform);
        fn CGContextDrawPDFPage(ctx: *mut c_void, page: *mut c_void);
        fn CGBitmapContextCreateImage(ctx: *mut c_void) -> *mut c_void;
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: *const c_void,
            size: usize,
            release_data: *const c_void,
        ) -> *mut c_void;
        fn CGDataProviderRelease(provider: *mut c_void);
        fn CGPDFDocumentCreateWithProvider(provider: *mut c_void) -> *mut c_void;
        fn CGPDFDocumentRelease(doc: *mut c_void);
        fn CGPDFDocumentIsEncrypted(doc: *mut c_void) -> bool;
        fn CGPDFDocumentIsUnlocked(doc: *mut c_void) -> bool;
        fn CGPDFDocumentGetNumberOfPages(doc: *mut c_void) -> usize;
        fn CGPDFDocumentGetPage(doc: *mut c_void, page_number: usize) -> *mut c_void;
        fn CGPDFPageGetBoxRect(page: *mut c_void, box_kind: i32) -> CGRect;
        fn CGPDFPageGetDrawingTransform(
            page: *mut c_void,
            box_kind: i32,
            rect: CGRect,
            rotate: i32,
            preserve_aspect_ratio: bool,
        ) -> CGAffineTransform;
    }

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn objc_release(obj: *mut c_void);
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    }

    struct CgImageGuard(*mut c_void);
    impl CgImageGuard {
        fn new(ptr: *mut c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
        fn as_ptr(&self) -> *mut c_void {
            self.0
        }
    }
    impl Drop for CgImageGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGImageRelease(self.0) };
            }
        }
    }

    struct CgColorSpaceGuard(*mut c_void);
    impl Drop for CgColorSpaceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGColorSpaceRelease(self.0) };
            }
        }
    }

    struct CgContextGuard(*mut c_void);
    impl Drop for CgContextGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGContextRelease(self.0) };
            }
        }
    }

    struct CgDataProviderGuard(*mut c_void);
    impl Drop for CgDataProviderGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGDataProviderRelease(self.0) };
            }
        }
    }

    struct CgPdfDocGuard(*mut c_void);
    impl Drop for CgPdfDocGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGPDFDocumentRelease(self.0) };
            }
        }
    }

    struct PoolGuard(*mut c_void);
    impl PoolGuard {
        fn push() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }
    impl Drop for PoolGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_autoreleasePoolPop(self.0) };
            }
        }
    }

    struct ObjcGuard(*mut c_void);
    impl ObjcGuard {
        fn new(ptr: *mut c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
        fn as_ptr(&self) -> *mut c_void {
            self.0
        }
    }
    impl Drop for ObjcGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_release(self.0) };
            }
        }
    }

    fn make_cf_dict(pairs: &[(CFRef, CFRef)]) -> Option<CfRef> {
        let keys: Vec<CFRef> = pairs.iter().map(|(k, _)| *k).collect();
        let vals: Vec<CFRef> = pairs.iter().map(|(_, v)| *v).collect();
        let raw = unsafe {
            CFDictionaryCreate(
                kCFAllocatorDefault,
                keys.as_ptr(),
                vals.as_ptr(),
                pairs.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        };
        CfRef::new(raw)
    }

    fn dict_i64(dict: CFRef, key: CFRef) -> Option<i64> {
        let num = unsafe { CFDictionaryGetValue(dict, key) };
        if num.is_null() {
            return None;
        }
        let mut out = 0i64;
        let ok =
            unsafe { CFNumberGetValue(num, K_CF_NUMBER_SINT64, (&raw mut out).cast::<c_void>()) };
        (ok != 0).then_some(out)
    }

    fn downscale_if_needed(img: &CgImageGuard, max_edge: usize) -> Option<CgImageGuard> {
        let (w, h) = unsafe {
            (
                CGImageGetWidth(img.as_ptr()),
                CGImageGetHeight(img.as_ptr()),
            )
        };
        let longest = w.max(h);
        if w == 0 || h == 0 || longest <= max_edge {
            return None;
        }
        let scale = (max_edge as f64) / (longest as f64);
        let tw = ((w as f64) * scale).round().max(1.0) as usize;
        let th = ((h as f64) * scale).round().max(1.0) as usize;
        let space = CgColorSpaceGuard(unsafe { CGColorSpaceCreateDeviceRGB() });
        if space.0.is_null() {
            return None;
        }
        let ctx = CgContextGuard(unsafe {
            CGBitmapContextCreate(
                ptr::null_mut(),
                tw,
                th,
                8,
                0,
                space.0,
                K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
            )
        });
        if ctx.0.is_null() {
            return None;
        }
        let rect = CGRect([0.0, 0.0, tw as f64, th as f64]);
        unsafe {
            CGContextSetInterpolationQuality(ctx.0, K_CG_INTERPOLATION_HIGH);
            CGContextDrawImage(ctx.0, rect, img.as_ptr());
            CgImageGuard::new(CGBitmapContextCreateImage(ctx.0))
        }
    }

    fn encode_cg_image_as_jpeg(img: &CgImageGuard) -> Option<Vec<u8>> {
        let scaled = downscale_if_needed(img, MAX_VISION_EDGE);
        let target = scaled.as_ref().unwrap_or(img);
        let uti = CfStr::new("public.jpeg")?;
        let mut smallest: Option<Vec<u8>> = None;
        for quality in [0.85f64, 0.72f64, 0.58f64] {
            let buf_raw = unsafe { CFDataCreateMutable(kCFAllocatorDefault, 0) };
            let Some(buf_guard) = CfRef::new(buf_raw.cast_const()) else {
                continue;
            };
            let dest_raw =
                unsafe { CGImageDestinationCreateWithData(buf_raw, uti.as_ptr(), 1, ptr::null()) };
            let Some(_dest_guard) = CfRef::new(dest_raw.cast_const()) else {
                continue;
            };
            let q_num = CfRef::new(unsafe {
                CFNumberCreate(
                    kCFAllocatorDefault,
                    K_CF_NUMBER_FLOAT64,
                    (&raw const quality).cast::<c_void>(),
                )
            })?;
            let props = make_cf_dict(&[(
                unsafe { kCGImageDestinationLossyCompressionQuality },
                q_num.as_ptr(),
            )])?;
            unsafe {
                CGImageDestinationAddImage(dest_raw, target.as_ptr(), props.as_ptr());
            }
            if !unsafe { CGImageDestinationFinalize(dest_raw) } {
                continue;
            }
            let len = unsafe { CFDataGetLength(buf_guard.as_ptr()) };
            if len <= 0 {
                continue;
            }
            let ptr = unsafe { CFDataGetBytePtr(buf_guard.as_ptr()) };
            if ptr.is_null() {
                continue;
            }
            let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
            if slice.len() <= MAX_VISION_JPEG_BYTES {
                return Some(slice.to_vec());
            }
            smallest = Some(slice.to_vec());
        }
        smallest
    }

    fn ensure_vision_loaded() -> bool {
        static LOADED: OnceLock<bool> = OnceLock::new();
        *LOADED.get_or_init(|| {
            let p = c"/System/Library/Frameworks/Vision.framework/Vision";
            !unsafe { dlopen(p.as_ptr(), RTLD_LAZY) }.is_null()
        })
    }

    unsafe fn msg0(obj: *mut c_void, sel: *mut c_void) -> *mut c_void {
        type Fn0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), Fn0>(objc_msgSend) };
        unsafe { f(obj, sel) }
    }

    unsafe fn msg1(obj: *mut c_void, sel: *mut c_void, a: *mut c_void) -> *mut c_void {
        type Fn1 = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), Fn1>(objc_msgSend) };
        unsafe { f(obj, sel, a) }
    }

    unsafe fn msg2(
        obj: *mut c_void,
        sel: *mut c_void,
        a: *mut c_void,
        b: *mut c_void,
    ) -> *mut c_void {
        type Fn2 =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), Fn2>(objc_msgSend) };
        unsafe { f(obj, sel, a, b) }
    }

    unsafe fn msg_set_isize(obj: *mut c_void, sel: *mut c_void, val: isize) {
        type FnI = unsafe extern "C" fn(*mut c_void, *mut c_void, isize);
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnI>(objc_msgSend) };
        unsafe { f(obj, sel, val) };
    }

    unsafe fn msg_set_bool(obj: *mut c_void, sel: *mut c_void, flag: bool) {
        type FnB = unsafe extern "C" fn(*mut c_void, *mut c_void, ObjcBool);
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnB>(objc_msgSend) };
        #[cfg(target_arch = "aarch64")]
        let val = flag;
        #[cfg(not(target_arch = "aarch64"))]
        let val = i8::from(flag);
        unsafe { f(obj, sel, val) };
    }

    unsafe fn msg_perform(
        obj: *mut c_void,
        sel: *mut c_void,
        reqs: *mut c_void,
        err: *mut *mut c_void,
    ) -> bool {
        type FnP = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut *mut c_void,
        ) -> ObjcBool;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnP>(objc_msgSend) };
        #[cfg(target_arch = "aarch64")]
        {
            unsafe { f(obj, sel, reqs, err) }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            unsafe { f(obj, sel, reqs, err) != 0 }
        }
    }

    unsafe fn msg_usize(obj: *mut c_void, sel: *mut c_void) -> usize {
        type FnU = unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnU>(objc_msgSend) };
        unsafe { f(obj, sel) }
    }

    unsafe fn msg_ptr_usize(obj: *mut c_void, sel: *mut c_void, idx: usize) -> *mut c_void {
        type FnPU = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnPU>(objc_msgSend) };
        unsafe { f(obj, sel, idx) }
    }

    unsafe fn msg_cstr(obj: *mut c_void, sel: *mut c_void) -> *const c_char {
        type FnC = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char;
        let f = unsafe { std::mem::transmute::<unsafe extern "C" fn(), FnC>(objc_msgSend) };
        unsafe { f(obj, sel) }
    }

    fn recognize_text_in_cg_image(img: &CgImageGuard) -> Result<String, String> {
        if !ensure_vision_loaded() {
            return Err("Apple Vision framework is unavailable on this Mac.".into());
        }
        let _pool = PoolGuard::push();
        unsafe {
            let req_cls = objc_getClass(c"VNRecognizeTextRequest".as_ptr());
            let handler_cls = objc_getClass(c"VNImageRequestHandler".as_ptr());
            let arr_cls = objc_getClass(c"NSArray".as_ptr());
            let dict_cls = objc_getClass(c"NSDictionary".as_ptr());
            if req_cls.is_null() || handler_cls.is_null() || arr_cls.is_null() || dict_cls.is_null()
            {
                return Err("Vision text recognition classes are unavailable.".into());
            }
            let s_alloc = sel_registerName(c"alloc".as_ptr());
            let s_init = sel_registerName(c"init".as_ptr());
            let req_alloc = msg0(req_cls, s_alloc);
            let Some(req) = ObjcGuard::new(msg0(req_alloc, s_init)) else {
                return Err("Could not allocate Vision text request.".into());
            };
            // VNRequestTextRecognitionLevelAccurate = 0
            msg_set_isize(
                req.as_ptr(),
                sel_registerName(c"setRecognitionLevel:".as_ptr()),
                0,
            );
            msg_set_bool(
                req.as_ptr(),
                sel_registerName(c"setUsesLanguageCorrection:".as_ptr()),
                true,
            );
            let req_array = msg1(
                arr_cls,
                sel_registerName(c"arrayWithObject:".as_ptr()),
                req.as_ptr(),
            );
            let empty_dict = msg0(dict_cls, sel_registerName(c"dictionary".as_ptr()));
            let h_alloc = msg0(handler_cls, s_alloc);
            let Some(handler) = ObjcGuard::new(msg2(
                h_alloc,
                sel_registerName(c"initWithCGImage:options:".as_ptr()),
                img.as_ptr(),
                empty_dict,
            )) else {
                return Err("Could not create Vision image handler.".into());
            };
            let mut ns_err: *mut c_void = ptr::null_mut();
            let ok = msg_perform(
                handler.as_ptr(),
                sel_registerName(c"performRequests:error:".as_ptr()),
                req_array,
                &raw mut ns_err,
            );
            if !ok {
                return Err("On-device Vision OCR could not read this image.".into());
            }
            let results = msg0(req.as_ptr(), sel_registerName(c"results".as_ptr()));
            if results.is_null() {
                return Ok(String::new());
            }
            let s_count = sel_registerName(c"count".as_ptr());
            let s_obj_at = sel_registerName(c"objectAtIndex:".as_ptr());
            let s_top = sel_registerName(c"topCandidates:".as_ptr());
            let s_string = sel_registerName(c"string".as_ptr());
            let s_utf8 = sel_registerName(c"UTF8String".as_ptr());
            let count = msg_usize(results, s_count);
            let mut lines = Vec::with_capacity(count);
            for i in 0..count {
                let obs = msg_ptr_usize(results, s_obj_at, i);
                if obs.is_null() {
                    continue;
                }
                let candidates = msg_ptr_usize(obs, s_top, 1);
                if candidates.is_null() || msg_usize(candidates, s_count) == 0 {
                    continue;
                }
                let top = msg_ptr_usize(candidates, s_obj_at, 0);
                if top.is_null() {
                    continue;
                }
                let ns_str = msg0(top, s_string);
                if ns_str.is_null() {
                    continue;
                }
                let cptr = msg_cstr(ns_str, s_utf8);
                if cptr.is_null() {
                    continue;
                }
                let text = CStr::from_ptr(cptr).to_string_lossy().trim().to_owned();
                if !text.is_empty() {
                    lines.push(text);
                }
            }
            Ok(lines.join("\n"))
        }
    }

    fn validate_image_dims(w: u64, h: u64, label: &str) -> Result<(u32, u32), String> {
        if w == 0 || h == 0 || w > i32::MAX as u64 || h > i32::MAX as u64 {
            return Err(format!("{label} dimensions exceed safety limit."));
        }
        if w.saturating_mul(h) > MAX_IMAGE_PIXELS {
            return Err(format!("{label} exceeds the 64 megapixel safety limit."));
        }
        Ok((w as u32, h as u32))
    }

    pub(super) fn decode_and_ocr_image(
        ext: &str,
        bytes: &[u8],
        transcode_to_jpeg: bool,
        cancel: &AtomicBool,
    ) -> Result<DecodedLocalImage, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        if bytes.is_empty() {
            return Err(format!("unreadable {ext} image"));
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err("Image exceeds the 25 MiB safety limit.".into());
        }
        let Ok(len) = isize::try_from(bytes.len()) else {
            return Err(format!("unreadable {ext} image"));
        };
        let cf_data = CfRef::new(unsafe { CFDataCreate(kCFAllocatorDefault, bytes.as_ptr(), len) })
            .ok_or_else(|| format!("unreadable {ext} image"))?;
        let src = CfRef::new(unsafe { CGImageSourceCreateWithData(cf_data.as_ptr(), ptr::null()) })
            .ok_or_else(|| format!("unreadable {ext} image"))?;
        let props =
            CfRef::new(unsafe { CGImageSourceCopyPropertiesAtIndex(src.as_ptr(), 0, ptr::null()) })
                .ok_or_else(|| format!("unreadable {ext} image"))?;
        let w = dict_i64(props.as_ptr(), unsafe { kCGImagePropertyPixelWidth })
            .filter(|&v| v > 0)
            .ok_or_else(|| format!("unreadable {ext} image"))? as u64;
        let h = dict_i64(props.as_ptr(), unsafe { kCGImagePropertyPixelHeight })
            .filter(|&v| v > 0)
            .ok_or_else(|| format!("unreadable {ext} image"))? as u64;
        validate_image_dims(w, h, "Image")?;
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        let no_cache = make_cf_dict(&[(unsafe { kCGImageSourceShouldCache }, unsafe {
            kCFBooleanFalse
        })])
        .ok_or_else(|| format!("unreadable {ext} image"))?;
        let cg_img = CgImageGuard::new(unsafe {
            CGImageSourceCreateImageAtIndex(src.as_ptr(), 0, no_cache.as_ptr())
        })
        .ok_or_else(|| format!("unreadable {ext} image"))?;
        let (width, height) = validate_image_dims(
            unsafe { CGImageGetWidth(cg_img.as_ptr()) } as u64,
            unsafe { CGImageGetHeight(cg_img.as_ptr()) } as u64,
            "Decoded image",
        )?;
        let jpeg_bytes = if transcode_to_jpeg {
            Some(
                encode_cg_image_as_jpeg(&cg_img)
                    .ok_or_else(|| format!("Could not encode {ext} photo for local vision."))?,
            )
        } else {
            None
        };
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        let ocr_text = recognize_text_in_cg_image(&cg_img)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Ok(DecodedLocalImage {
            width,
            height,
            jpeg_bytes,
            ocr_text,
        })
    }

    fn render_pdf_page_cg(doc: &CgPdfDocGuard, page_idx_0: usize) -> Option<CgImageGuard> {
        let page = unsafe { CGPDFDocumentGetPage(doc.0, page_idx_0.saturating_add(1)) };
        if page.is_null() {
            return None;
        }
        let media = unsafe { CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX) };
        let (mw, mh) = (media.0[2], media.0[3]);
        if !mw.is_finite() || !mh.is_finite() || mw <= 0.0 || mh <= 0.0 {
            return None;
        }
        let longest = mw.max(mh);
        let base_scale: f64 = if longest >= 800.0 { 1.0 } else { 1.5 };
        let scale = base_scale.min(MAX_PDF_RENDER_EDGE / longest);
        let w = ((mw * scale).round() as usize).clamp(1, 2048);
        let h = ((mh * scale).round() as usize).clamp(1, 2048);
        let space = CgColorSpaceGuard(unsafe { CGColorSpaceCreateDeviceRGB() });
        if space.0.is_null() {
            return None;
        }
        let ctx = CgContextGuard(unsafe {
            CGBitmapContextCreate(
                ptr::null_mut(),
                w,
                h,
                8,
                0,
                space.0,
                K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
            )
        });
        if ctx.0.is_null() {
            return None;
        }
        let rect = CGRect([0.0, 0.0, w as f64, h as f64]);
        unsafe {
            CGContextSetInterpolationQuality(ctx.0, K_CG_INTERPOLATION_HIGH);
            CGContextSetRGBFillColor(ctx.0, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(ctx.0, rect);
            let xform = CGPDFPageGetDrawingTransform(page, K_CG_PDF_MEDIA_BOX, rect, 0, true);
            CGContextConcatCTM(ctx.0, xform);
            CGContextDrawPDFPage(ctx.0, page);
            CgImageGuard::new(CGBitmapContextCreateImage(ctx.0))
        }
    }

    pub(super) fn ocr_pdf_pages(
        bytes: &[u8],
        page_indices: &[usize],
        cancel: &AtomicBool,
    ) -> PdfOcrOutput {
        let mut out = PdfOcrOutput::default();
        if page_indices.is_empty() {
            return out;
        }
        if !ensure_vision_loaded() {
            out.failed_pages = page_indices.to_vec();
            out.unavailable_reason = Some("Apple Vision OCR is unavailable on this Mac.".into());
            return out;
        }
        // Keep `provider` alive longer than `doc` (`doc` drops first).
        let provider = CgDataProviderGuard(unsafe {
            CGDataProviderCreateWithData(
                ptr::null_mut(),
                bytes.as_ptr().cast::<c_void>(),
                bytes.len(),
                ptr::null(),
            )
        });
        if provider.0.is_null() {
            out.failed_pages = page_indices.to_vec();
            out.unavailable_reason = Some("Could not open PDF for on-device OCR.".into());
            return out;
        }
        let doc = CgPdfDocGuard(unsafe { CGPDFDocumentCreateWithProvider(provider.0) });
        if doc.0.is_null() {
            out.failed_pages = page_indices.to_vec();
            out.unavailable_reason = Some("Could not render PDF pages for on-device OCR.".into());
            return out;
        }
        if unsafe { CGPDFDocumentIsEncrypted(doc.0) && !CGPDFDocumentIsUnlocked(doc.0) } {
            out.failed_pages = page_indices.to_vec();
            out.unavailable_reason = Some("Password-protected PDF cannot be OCR'd.".into());
            return out;
        }
        let total = unsafe { CGPDFDocumentGetNumberOfPages(doc.0) };
        for &idx in page_indices {
            if cancel.load(Ordering::Relaxed) {
                out.cancelled = true;
                return out;
            }
            if idx >= total {
                out.failed_pages.push(idx);
                continue;
            }
            let Some(cg) = render_pdf_page_cg(&doc, idx) else {
                out.failed_pages.push(idx);
                continue;
            };
            match recognize_text_in_cg_image(&cg) {
                Ok(text) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        out.pages.push((idx, trimmed.to_owned()));
                    }
                }
                Err(_) => out.failed_pages.push(idx),
            }
        }
        out
    }

    pub(super) fn convert_media_to_wav(
        src_path: &Path,
        dst_wav_path: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        let mut child = Command::new("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(src_path)
            .arg(dst_wav_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start macOS audio converter: {e}"))?;
        let deadline = Instant::now() + AFCONVERT_TIMEOUT;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cancelled.".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    return Err(
                        "Could not extract an audio track from this recording on this Mac.".into(),
                    );
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("Timed out extracting audio track from recording.".into());
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Failed waiting for macOS audio converter: {e}"));
                }
            }
        }
    }
}
