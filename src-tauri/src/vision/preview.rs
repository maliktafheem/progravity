//! Small copies of what a look showed Gemini, so the chat's trace can show them too.
//! An image or screenshot becomes one JPEG, a PDF its first pages. They are
//! drawn with Windows' own decoders and PDF renderer, kept in `looks/<chat>/` beside the chats' files
//! and removed once their chat is gone (`sweep`).
use crate::attach::Attachment;
use std::path::PathBuf;

/// The longest side of a preview of an image, in pixels.
const MAX_SIDE: u32 = 1600;
/// A PDF page's preview width, in pixels.
const PAGE_WIDTH: u32 = 1000;
/// Pages shown of a PDF: the trace is a glance, not a reader.
const MAX_PAGES: u32 = 6;

fn dir() -> Result<PathBuf, String> {
    crate::store::data_dir().map(|d| crate::store::beside(&d).join("looks"))
}

/// An id the store made: letters and digits only, so it can never leave the folder.
fn plain_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Previews of `files` for `chat`, as "<chat>/<id>" in order. A file Windows cannot draw is left
/// out (logged), since the look itself does not depend on it.
pub fn make(chat: &str, files: &[Attachment]) -> Vec<String> {
    if !plain_id(chat) { return vec![]; }
    let mut out = vec![];
    for f in files {
        let pages = if f.name.to_lowercase().ends_with(".pdf") { render::pdf(&f.path, PAGE_WIDTH, 0..MAX_PAGES) }
            else if f.image { render::image(&f.path, MAX_SIDE).map(|p| vec![p]) }
            else { continue };
        let saved = pages.and_then(|pages| {
            let folder = dir()?.join(chat);
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            pages.into_iter().map(|jpeg| {
                let id = crate::store::new_id();
                std::fs::write(folder.join(format!("{id}.jpg")), jpeg).map_err(|e| e.to_string())?;
                Ok(format!("{chat}/{id}"))
            }).collect::<Result<Vec<_>, String>>()
        });
        match saved {
            Ok(ids) => out.extend(ids),
            Err(e) => crate::log::add(format!("look: no preview of {} ({e})", f.name)),
        }
    }
    out
}

/// Save a downloaded generated image, video or track for `chat`, returning `"<chat>/<id>"` for
/// `look_image`. Rejects other payloads, images over 16 MB and videos or tracks over 100 MB; cleaned
/// up automatically by `sweep()`.
pub fn save_generated(chat: &str, bytes: &[u8]) -> Option<String> {
    let kind = format(bytes)?;
    let media = matches!(kind, "mp4" | "mp3");
    let max = if media { 100 } else { 16 } * 1024 * 1024;
    if !plain_id(chat) || bytes.len() > max {
        return None;
    }
    let folder = dir().ok()?.join(chat);
    std::fs::create_dir_all(&folder).ok()?;
    let id = crate::store::new_id();
    // Images keep the .jpg name every preview has (the UI reads the type from the bytes).
    std::fs::write(folder.join(format!("{id}.{}", if media { kind } else { "jpg" })), bytes).ok()?;
    Some(format!("{chat}/{id}"))
}

/// A generated file's type from its first bytes: "png", "jpg", "webp", "mp4" or "mp3".
pub fn format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("png"); }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) { return Some("jpg"); }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" { return Some("mp4"); }
    // Lyria's tracks start with an ID3 tag (live 2026-12-19); a bare MPEG audio frame starts with
    // its 11-bit sync word.
    if bytes.starts_with(b"ID3") || bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0 { return Some("mp3"); }
    (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP").then_some("webp")
}

/// The kept file of `"<chat>/<id>"`: a preview or generated image (.jpg), or a generated video (.mp4)
/// or track (.mp3).
pub(crate) fn kept(image: &str) -> Option<PathBuf> {
    let (chat, id) = image.split_once('/').filter(|(c, i)| plain_id(c) && plain_id(i))?;
    // Also where it was kept before the chats had files of their own.
    let folders = [dir().ok()?, crate::store::data_dir().ok()?.join("looks")];
    folders.iter().flat_map(|dir| ["jpg", "mp4", "mp3"].map(|ext| dir.join(chat).join(format!("{id}.{ext}")))).find(|p| p.is_file())
}

/// A kept generated image's or video's bytes ("<chat>/<id>" as `save_generated` returned it).
pub fn generated(image: &str) -> Option<Vec<u8>> {
    std::fs::read(kept(image)?).ok()
}

/// A preview's bytes, for the trace ("<chat>/<id>" as `make` returned it).
#[tauri::command]
pub async fn look_image(webview: tauri::Webview, image: String) -> Result<tauri::ipc::Response, String> {
    crate::attach::main_only(&webview)?;
    let path = kept(&image).ok_or("This preview is no longer kept.")?;
    let bytes = tokio::fs::read(&path).await.map_err(|_| "This preview is no longer kept.")?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// For the file view (files/show.rs).
pub(crate) fn pdf_pages(path: &std::path::Path) -> Result<u32, String> { render::pdf_pages(path) }

type PdfPageKey = (PathBuf, u64, u64, u32, u32);
type PdfPageCacheQueue = std::collections::VecDeque<(PdfPageKey, Vec<u8>)>;

static PDF_PAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<PdfPageCacheQueue>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::VecDeque::with_capacity(16)));

pub(crate) fn pdf_page(path: &std::path::Path, width: u32, page: u32) -> Result<Vec<u8>, String> {
    let key = std::fs::metadata(path).ok().and_then(|m| {
        let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
        Some((path.to_path_buf(), m.len(), mtime, width, page))
    });
    if let Some(ref k) = key {
        let mut cache = PDF_PAGE_CACHE.lock().unwrap();
        if let Some(pos) = cache.iter().position(|(ck, _)| ck == k) {
            let entry = cache.remove(pos).unwrap();
            let bytes = entry.1.clone();
            cache.push_back(entry);
            return Ok(bytes);
        }
    }
    let bytes = render::pdf(path, width, page..page + 1)?.pop().ok_or_else(|| "The PDF has no such page.".to_string())?;
    if let Some(k) = key {
        let mut cache = PDF_PAGE_CACHE.lock().unwrap();
        if cache.len() >= 16 {
            cache.pop_front();
        }
        cache.push_back((k, bytes.clone()));
    }
    Ok(bytes)
}

/// Remove previews `make` returned (a look that failed after all).
pub fn remove(images: &[String]) {
    for path in images.iter().filter_map(|image| kept(image)) {
        let _ = std::fs::remove_file(path);
    }
}

/// Remove a chat's previews (it left the bin for good).
pub fn remove_chat(root: &std::path::Path, chat: &str) {
    if !plain_id(chat) { return; }
    for home in [crate::store::beside(root), root.into()] {
        match std::fs::remove_dir_all(home.join("looks").join(chat)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => crate::log::add(format!("look: could not remove a chat's previews ({e})")),
            _ => {}
        }
    }
}

/// Remove the previews of chats the app no longer has (chats in the bin keep theirs), where this version
/// keeps them: those beside chats.json are the older version's.
pub fn sweep() {
    let Ok(root) = dir() else { return };
    let Ok(entries) = std::fs::read_dir(&root) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !crate::store::leavings_kept(&name) {
            if let Err(err) = std::fs::remove_dir_all(e.path()) { crate::log::add(format!("look: could not remove old previews ({err})")); }
        }
    }
}

#[cfg(windows)]
mod render {
    use std::path::Path;
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
                            BitmapTransform, ColorManagementMode, ExifOrientationMode},
        Storage::{FileAccessMode, StorageFile, Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream}},
    };

    fn err(e: windows::core::Error) -> String { e.message().to_string() }

    fn file(path: &Path) -> Result<StorageFile, String> {
        StorageFile::GetFileFromPathAsync(&windows::core::HSTRING::from(path.as_os_str())).map_err(err)?.join().map_err(err)
    }

    fn bytes(stream: &InMemoryRandomAccessStream) -> Result<Vec<u8>, String> {
        let size = u32::try_from(stream.Size().map_err(err)?).map_err(|_| "The preview is too large.")?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).map_err(err)?).map_err(err)?;
        reader.LoadAsync(size).map_err(err)?.join().map_err(err)?;
        let mut out = vec![0; size as usize];
        reader.ReadBytes(&mut out).map_err(err)?;
        Ok(out)
    }

    /// An image scaled to fit `max_side`, upright per its EXIF orientation, as a JPEG.
    pub fn image(path: &Path, max_side: u32) -> Result<Vec<u8>, String> {
        let stream: IRandomAccessStream = file(path)?.OpenAsync(FileAccessMode::Read).map_err(err)?.join().map_err(err)?;
        let decoder = BitmapDecoder::CreateAsync(&stream).map_err(err)?.join().map_err(err)?;
        let (w, h) = (decoder.PixelWidth().map_err(err)?, decoder.PixelHeight().map_err(err)?);
        let (ow, oh) = (decoder.OrientedPixelWidth().map_err(err)?, decoder.OrientedPixelHeight().map_err(err)?);
        if w == 0 || h == 0 || ow == 0 || oh == 0 { return Err("The image has no size.".into()); }
        let scale = (f64::from(max_side) / f64::from(ow.max(oh))).min(1.0);
        let scaled = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
        // BitmapTransform scales before applying EXIF orientation, so it takes the stored size
        // while the encoder receives the oriented output size.
        let (sw, sh) = (scaled(w), scaled(h));
        let (ew, eh) = (scaled(ow), scaled(oh));
        let transform = BitmapTransform::new().map_err(err)?;
        transform.SetScaledWidth(sw).map_err(err)?;
        transform.SetScaledHeight(sh).map_err(err)?;
        transform.SetInterpolationMode(BitmapInterpolationMode::Fant).map_err(err)?;
        let pixels = decoder.GetPixelDataTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, &transform,
            ExifOrientationMode::RespectExifOrientation, ColorManagementMode::DoNotColorManage)
            .map_err(err)?.join().map_err(err)?.DetachPixelData().map_err(err)?;
        let out = InMemoryRandomAccessStream::new().map_err(err)?;
        let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::JpegEncoderId().map_err(err)?, &out).map_err(err)?.join().map_err(err)?;
        encoder.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, ew, eh, 96.0, 96.0, &pixels).map_err(err)?;
        encoder.FlushAsync().map_err(err)?.join().map_err(err)?;
        bytes(&out)
    }

    // Windows.Data.Pdf can retain a Direct3D device past graphics driver shutdown.
    // Let COM release unused libraries after the document and pages drop, including on error.
    struct PdfCleanup;
    impl Drop for PdfCleanup {
        fn drop(&mut self) {
            // SAFETY: COM checks which libraries can unload and applies its normal delay.
            unsafe { windows::Win32::System::Com::CoFreeUnusedLibraries() }
        }
    }

    fn document(path: &Path) -> Result<PdfDocument, String> {
        PdfDocument::LoadFromFileAsync(&file(path)?).map_err(err)?.join().map_err(err)
    }

    pub fn pdf_pages(path: &Path) -> Result<u32, String> {
        let _cleanup = PdfCleanup;
        document(path)?.PageCount().map_err(err)
    }

    /// These pages of a PDF (counted from 0, those it has), each `width` pixels wide, as JPEGs.
    pub fn pdf(path: &Path, width: u32, pages: std::ops::Range<u32>) -> Result<Vec<Vec<u8>>, String> {
        let _cleanup = PdfCleanup;
        let doc = document(path)?;
        let options = PdfPageRenderOptions::new().map_err(err)?;
        options.SetDestinationWidth(width).map_err(err)?;
        options.SetBitmapEncoderId(BitmapEncoder::JpegEncoderId().map_err(err)?).map_err(err)?;
        (pages.start..doc.PageCount().map_err(err)?.min(pages.end)).map(|i| {
            let out = InMemoryRandomAccessStream::new().map_err(err)?;
            doc.GetPage(i).map_err(err)?.RenderWithOptionsToStreamAsync(&out, &options).map_err(err)?.join().map_err(err)?;
            bytes(&out)
        }).collect()
    }
}

#[cfg(not(windows))]
mod render {
    use std::path::Path;
    pub fn image(_: &Path, _: u32) -> Result<Vec<u8>, String> { Err("Previews work on Windows only.".into()) }
    pub fn pdf(_: &Path, _: u32, _: std::ops::Range<u32>) -> Result<Vec<Vec<u8>>, String> { Err("Previews work on Windows only.".into()) }
    pub fn pdf_pages(_: &Path) -> Result<u32, String> { Err("Previews work on Windows only.".into()) }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// The file view's PDF: how many pages it has, and one page at a time (files/show.rs).
    #[test]
    fn a_pdf_shows_page_by_page() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two.pdf");
        let parts = ["<</Type/Catalog/Pages 2 0 R>>", "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>", "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>"];
        let mut out = String::from("%PDF-1.4\n");
        let at: Vec<usize> = parts.iter().enumerate().map(|(i, part)| { let at = out.len(); out.push_str(&format!("{} 0 obj{part}endobj\n", i + 1)); at }).collect();
        let table = out.len();
        out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", parts.len() + 1));
        for at in at { out.push_str(&format!("{at:010} 00000 n \n")); }
        out.push_str(&format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF", parts.len() + 1));
        std::fs::write(&path, out).unwrap();
        assert_eq!(pdf_pages(&path).unwrap(), 2);
        assert!(pdf_page(&path, 300, 1).unwrap().starts_with(&[0xFF, 0xD8]), "a JPEG");
        assert!(pdf_page(&path, 300, 2).is_err());
        std::fs::write(&path, "not a PDF").unwrap();
        assert!(pdf_pages(&path).is_err());
    }

    #[test]
    fn previews_a_png_scaled_down_as_a_jpeg_and_ids_stay_in_their_folder() {
        let dir = std::env::temp_dir().join(format!("progravity-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("wide.png");
        let mut data = vec![];
        let mut enc = png::Encoder::new(&mut data, 3200, 400);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&vec![200u8; 3200 * 400 * 3]).unwrap();
        w.finish().unwrap();
        std::fs::write(&png, data).unwrap();
        let jpeg = render::image(&png, MAX_SIDE).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "a JPEG");
        let size = jpeg.len();
        assert!(size < 200_000, "small: {size} bytes");
        std::fs::remove_dir_all(&dir).unwrap();
        for bad in ["", "..", "a/b", "a\\b", "x.y", "ab cd"] { assert!(!plain_id(bad), "{bad}"); }
        assert!(plain_id("X8PhsoJv51XR"));
    }

    #[test]
    fn previews_a_jpeg_upright_and_scaled_by_exif_orientation() {
        use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat,
                                         BitmapTransform, ColorManagementMode, ExifOrientationMode};
        use windows::Storage::{FileAccessMode, StorageFile, Streams::IRandomAccessStream};

        let open = |path: &std::path::Path, mode| -> IRandomAccessStream {
            let f = StorageFile::GetFileFromPathAsync(&windows::core::HSTRING::from(path.as_os_str())).unwrap().join().unwrap();
            f.OpenAsync(mode).unwrap().join().unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let (w, h) = (64u32, 32u32);
        // Stored pixels: left half red, right half blue. Orientation 6 (90 deg CW) places red on top.
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(if x < w / 2 { &[0, 0, 255, 255] } else { &[255, 0, 0, 255] });
            }
        }
        let raw = dir.path().join("raw.jpg");
        std::fs::write(&raw, []).unwrap();
        {
            let stream = open(&raw, FileAccessMode::ReadWrite);
            let enc = BitmapEncoder::CreateAsync(BitmapEncoder::JpegEncoderId().unwrap(), &stream).unwrap().join().unwrap();
            enc.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, w, h, 96.0, 96.0, &bgra).unwrap();
            enc.FlushAsync().unwrap().join().unwrap();
        }
        let base = std::fs::read(&raw).unwrap();
        let o = 6u16.to_le_bytes();
        let app1 = [
            0xFF, 0xE1, 0x00, 0x22,
            b'E', b'x', b'i', b'f', 0, 0,
            b'I', b'I', 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00,
            0x01, 0x00,
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, o[0], o[1], 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        ];
        // Insert after APP0 if present so JFIF stays first, otherwise right after SOI.
        assert!(base.starts_with(&[0xFF, 0xD8]));
        let at = if base.len() >= 6 && base[2..4] == [0xFF, 0xE0] {
            4 + usize::from(u16::from_be_bytes([base[4], base[5]]))
        } else { 2 };
        assert!(at <= base.len());
        let mut tagged = Vec::with_capacity(base.len() + app1.len());
        tagged.extend_from_slice(&base[..at]);
        tagged.extend_from_slice(&app1);
        tagged.extend_from_slice(&base[at..]);
        let src = dir.path().join("oriented.jpg");
        std::fs::write(&src, tagged).unwrap();

        let in_stream = open(&src, FileAccessMode::Read);
        let in_dec = BitmapDecoder::CreateAsync(&in_stream).unwrap().join().unwrap();
        assert_eq!((in_dec.PixelWidth().unwrap(), in_dec.PixelHeight().unwrap()), (w, h));
        assert_eq!((in_dec.OrientedPixelWidth().unwrap(), in_dec.OrientedPixelHeight().unwrap()), (h, w));

        // Unscaled (MAX_SIDE) and downscaled (31 -> 16x31, testing fractional rounding on both pairs).
        for (max_side, ew, eh) in [(MAX_SIDE, h, w), (31, 16, 31)] {
            let preview = render::image(&src, max_side).unwrap();
            let out_path = dir.path().join(format!("preview-{max_side}.jpg"));
            std::fs::write(&out_path, preview).unwrap();
            let out_stream = open(&out_path, FileAccessMode::Read);
            let out_dec = BitmapDecoder::CreateAsync(&out_stream).unwrap().join().unwrap();
            assert_eq!((out_dec.PixelWidth().unwrap(), out_dec.PixelHeight().unwrap()), (ew, eh));
            assert_eq!((out_dec.OrientedPixelWidth().unwrap(), out_dec.OrientedPixelHeight().unwrap()), (ew, eh));
            let transform = BitmapTransform::new().unwrap();
            let pixels = out_dec.GetPixelDataTransformedAsync(
                BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, &transform,
                ExifOrientationMode::IgnoreExifOrientation, ColorManagementMode::DoNotColorManage,
            ).unwrap().join().unwrap().DetachPixelData().unwrap();
            let px = |x: u32, y: u32| {
                let i = ((y * ew + x) * 4) as usize;
                (pixels[i + 2], pixels[i]) // (R, B)
            };
            let (tr, tb) = px(ew / 2, eh / 4);
            let (br, bb) = px(ew / 2, eh * 3 / 4);
            assert!(tr > 200 && tb < 60, "top should be red, got R={tr} B={tb}");
            assert!(bb > 200 && br < 60, "bottom should be blue, got R={br} B={bb}");
        }
    }

    #[test]
    fn save_generated_rejects_non_images_and_invalid_chat_ids() {
        let png = b"\x89PNG\r\n\x1a\n0000";
        assert!(save_generated("../escape", png).is_none());
        assert!(save_generated("validChat1", b"<html>not an image</html>").is_none());
        assert!(save_generated("validChat1", b"").is_none());
        assert_eq!(format(b"\0\0\0\x18ftypmp42\0\0\0\0"), Some("mp4"), "a video from Veo");
        assert_eq!(format(b"ID3\x03\0\0\0\0\x3c\x50"), Some("mp3"), "a track from Lyria");
        assert_eq!(format(&[0xff, 0xfb, 0x90, 0x64]), Some("mp3"), "an MPEG audio frame");
        assert_eq!(format(b"\0\0\0\x18ftyp"), None, "too short to tell");
    }
}
