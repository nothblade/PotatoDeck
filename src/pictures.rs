//! What a picture file is, and how it is opened: by its content, never by its name.
//!
//! Windows' own decoders read PNG, JPEG, GIF, BMP, TIFF and icons on every PC, and AVIF, HEIC and JPEG XL where
//! the extension for them is installed. WebP, moving ones too, is read here, so that it needs no extension.
//! `why` says in plain words what is the matter with a file that could not be read.

use std::io::{Cursor, ErrorKind, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};

use image_webp::WebPDecoder;
use windows::core::{Error, Interface, Result, HRESULT, HSTRING};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand,
};

use crate::theme::{no_room, too_large, zeroed};

/// What the file dialogs list.
pub const FILTER: &str = "Pictures and GIFs\0*.png;*.jpg;*.jpeg;*.jfif;*.jpe;*.gif;*.webp;*.bmp;*.dib;*.avif;*.heic;*.heif;*.hif;*.jxl;*.tif;*.tiff;*.ico;*.cur;*.jxr;*.wdp;*.dds\0All files (*.*)\0*.*\0";

/// What a picture in a theme file may be called; its content is recognised by itself.
pub const ENDINGS: [&str; 21] =
    ["png", "jpg", "jpeg", "jfif", "jpe", "gif", "webp", "bmp", "dib", "avif", "heic", "heif", "hif", "jxl", "tif", "tiff", "ico", "cur", "jxr", "wdp", "dds"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Jpeg,
    Webp,
    Icon,
    Avif,
    Heic,
    Jxl,
    /// Any other picture that Windows reads by itself.
    Known,
    Svg,
    Photoshop,
    Video,
    /// Tried all the same: a decoder for it may be installed.
    Unknown,
}

/// What the file is, by its first bytes.
fn kind(b: &[u8]) -> Kind {
    let at = |i: usize, mark: &[u8]| b.get(i..).is_some_and(|rest| rest.starts_with(mark));
    if at(0, &[0xFF, 0xD8, 0xFF]) {
        Kind::Jpeg
    } else if at(0, b"RIFF") {
        match b.get(8..12) {
            Some(b"WEBP") => Kind::Webp,
            Some(b"AVI ") => Kind::Video,
            _ => Kind::Unknown,
        }
    } else if at(4, b"ftyp") {
        // The main brand, then (after a version) the others it goes by.
        let end = (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).min(b.len());
        let brands: Vec<&[u8]> = b.get(8..end).unwrap_or(&[]).chunks_exact(4).enumerate().filter(|(n, _)| *n != 1).map(|(_, brand)| brand).collect();
        let any = |of: &[&[u8; 4]]| brands.iter().any(|brand| of.iter().any(|mark| brand == &mark.as_slice()));
        if any(&[b"avif", b"avis"]) {
            Kind::Avif
        } else if any(&[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1"]) {
            Kind::Heic
        } else {
            Kind::Video
        }
    } else if at(0, &[0xFF, 0x0A]) || at(0, b"\0\0\0\x0CJXL ") {
        Kind::Jxl
    } else if at(0, &[0, 0, 1, 0]) || at(0, &[0, 0, 2, 0]) {
        Kind::Icon
    } else if [&b"\x89PNG"[..], b"GIF8", b"BM", b"II*\0", b"MM\0*", b"II\xBC", b"DDS "].iter().any(|mark| at(0, mark)) {
        Kind::Known
    } else if at(0, b"8BPS") {
        Kind::Photoshop
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        Kind::Video
    } else if b.windows(4).any(|part| part.eq_ignore_ascii_case(b"<svg")) {
        Kind::Svg
    } else {
        Kind::Unknown
    }
}

/// The first bytes of a file.
fn head(path: &str) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(4200);
    std::fs::File::open(path)?.take(4200).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Why a file cannot be shown as a picture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reason {
    Missing,
    /// Another program holds it, or Windows does not allow it to be opened.
    Closed,
    Empty,
    NoPicture,
    Damaged,
    Video,
    Svg,
    Photoshop,
    NoAvif,
    NoHeic,
    NoJxl,
    Other,
}

impl Reason {
    /// On one line, for beside the file's name.
    pub fn note(self) -> &'static str {
        match self {
            Reason::Missing => "file not found",
            Reason::Closed => "Windows does not let it be opened",
            Reason::Empty => "the file is empty",
            Reason::NoPicture => "not a picture",
            Reason::Damaged => "the file is damaged",
            Reason::Video => "a video, not a picture",
            Reason::Svg => "SVG drawings cannot be shown",
            Reason::Photoshop => "Photoshop files cannot be shown",
            Reason::NoAvif => "needs \"AV1 Video Extension\" from the Microsoft Store",
            Reason::NoHeic => "needs the HEIF and HEVC extensions from the Microsoft Store",
            Reason::NoJxl => "needs \"JPEG XL Image Extension\" from the Microsoft Store",
            Reason::Other => "cannot be read",
        }
    }

    /// In two or three words, for the list of the free pictures.
    pub fn short(self) -> &'static str {
        match self {
            Reason::Missing => "not found",
            Reason::Empty => "empty file",
            Reason::NoPicture => "not a picture",
            Reason::Damaged => "damaged",
            Reason::Video => "a video",
            Reason::NoAvif | Reason::NoHeic | Reason::NoJxl => "no extension",
            _ => "cannot be read",
        }
    }

    /// Whole sentences, for the empty preview: what is the matter, and what helps.
    pub fn told(self) -> &'static str {
        match self {
            Reason::Missing => "The file is not there any more.\nIt was moved, renamed or deleted: add it again.",
            Reason::Closed => "Windows does not let this file be opened.\nAnother program may be using it.",
            Reason::Empty => "This file is empty.",
            Reason::NoPicture => "This file is not a picture.",
            Reason::Damaged => "This picture's file is damaged or not whole.\nCopy or download it again.",
            Reason::Video => "This is a video, not a picture.\nA moving GIF or WebP works.",
            Reason::Svg => "SVG drawings cannot be shown.\nSave it as PNG.",
            Reason::Photoshop => "Photoshop files cannot be shown.\nSave it as PNG.",
            Reason::NoAvif => "Windows needs an extension for AVIF pictures.\nGet \"AV1 Video Extension\" (free) in the Microsoft Store,\nor save the picture as PNG or JPG.",
            Reason::NoHeic => "Windows needs an extension for HEIC pictures.\nGet \"HEIF Image Extensions\" and \"HEVC Video Extensions\"\nin the Microsoft Store, or save the picture as JPG.",
            Reason::NoJxl => "Windows needs an extension for JPEG XL pictures.\nGet \"JPEG XL Image Extension\" (free) in the Microsoft Store,\nor save the picture as PNG or JPG.",
            Reason::Other => "This picture cannot be read.",
        }
    }
}

/// Why `path` could not be read, when that failed with `error`.
pub fn why(path: &str, error: &Error) -> Reason {
    let bytes = match head(path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return match e.kind() {
                _ if std::path::Path::new(path).is_dir() => Reason::NoPicture,
                ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename => Reason::Missing,
                // 32, 33: another program holds the file or a part of it.
                _ if e.kind() == ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33)) => Reason::Closed,
                _ => Reason::Other,
            }
        }
    };
    if bytes.is_empty() {
        return Reason::Empty;
    }
    let lacks = no_decoder(error.code());
    match kind(&bytes) {
        Kind::Unknown => Reason::NoPicture,
        Kind::Video => Reason::Video,
        Kind::Svg => Reason::Svg,
        Kind::Photoshop => Reason::Photoshop,
        Kind::Avif if lacks => Reason::NoAvif,
        Kind::Heic if lacks => Reason::NoHeic,
        Kind::Jxl if lacks => Reason::NoJxl,
        _ => Reason::Damaged,
    }
}

/// The file is a WebP that says it moves.
pub fn moving_webp(path: &str) -> bool {
    head(path).is_ok_and(|b| kind(&b) == Kind::Webp && b.get(12..16) == Some(b"VP8X") && b.get(20).is_some_and(|flags| flags & 2 != 0))
}

/// The error says that Windows has nothing to read such a file with. (The container of an AVIF or HEIC may be
/// known while the video format inside it is not: that comes from Media Foundation.)
fn no_decoder(code: HRESULT) -> bool {
    // WINCODEC_ERR_COMPONENTNOTFOUND, _COMPONENTINITIALIZEFAILURE, MF_E_TOPO_CODEC_NOT_FOUND, MF_E_INVALIDMEDIATYPE,
    // MF_E_TRANSFORM_TYPE_NOT_SET, REGDB_E_CLASSNOTREG.
    matches!(code.0 as u32, 0x88982F50 | 0x88982F8B | 0xC00D5212 | 0xC00D36B4 | 0xC00D6D60 | 0x80040154)
}

/// Windows' decoder for a file, found by its content, and which of its pictures to show when it does not move.
pub unsafe fn open(wic: &IWICImagingFactory, path: &str) -> Result<(IWICBitmapDecoder, u32)> {
    let stream = wic.CreateStream()?;
    stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_READ.0)?;
    let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let count = decoder.GetFrameCount().unwrap_or(1);
    let best = head(path).ok().filter(|bytes| count > 1 && kind(bytes) == Kind::Icon).map_or(0, |bytes| largest_icon(&bytes));
    Ok((decoder, if best < count { best } else { 0 }))
}

/// Which picture of an icon file is the largest, and of several such the one with the most colours.
fn largest_icon(b: &[u8]) -> u32 {
    let count = b.get(4..6).map_or(0, |n| u16::from_le_bytes([n[0], n[1]]) as usize);
    // 0 stands for 256.
    let size = |v: u8| if v == 0 { 256 } else { v as u32 };
    let entries = b.get(6..).unwrap_or(&[]).chunks_exact(16).take(count);
    let mut best = (0, 0);
    for (n, e) in (0u32..).zip(entries) {
        // A mouse pointer has its tip where an icon has its number of colours.
        let colours = if b[2] == 1 { u16::from_le_bytes([e[6], e[7]]).min(32) as u32 } else { 0 };
        let worth = size(e[0]) * size(e[1]) * 64 + colours;
        if worth > best.0 {
            best = (worth, n);
        }
    }
    best.1
}

/// The picture (of a moving one the first frame) for a preview, to be made smaller. `most`: the bytes it may take.
pub unsafe fn first(wic: &IWICImagingFactory, path: &str, most: usize) -> Result<IWICBitmapSource> {
    let mut large = None;
    if let Some(webp) = Webp::open(path, most) {
        match webp.and_then(|mut webp| Ok((webp.w, webp.h, webp.next()?))) {
            Ok((w, h, Some((pixels, _)))) => return wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, &pixels)?.cast(),
            // (A still one that is too large: Windows may be able to read it smaller.)
            Err(error) if error.code() == too_large().code() && !moving_webp(path) => large = Some(error),
            Err(error) if error.code() != E_FAIL => return Err(error),
            _ => {}
        }
    }
    let (decoder, best) = open(wic, path).map_err(|error| large.take().unwrap_or(error))?;
    to_shrink(wic, path, decoder.GetFrame(best)?)
}

/// What the picture of a file is made smaller from.
pub unsafe fn to_shrink(wic: &IWICImagingFactory, path: &str, frame: IWICBitmapFrameDecode) -> Result<IWICBitmapSource> {
    if head(path).is_ok_and(|bytes| kind(&bytes) == Kind::Jpeg) {
        // Nothing is see-through in it, and Windows makes it smaller while it reads it.
        return frame.cast();
    }
    // Premultiplied before it is made smaller: else the colours of see-through pixels show at the edges.
    let converter = wic.CreateFormatConverter()?;
    converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    converter.cast()
}

/// A WebP file and its frames, one after the other.
pub struct Webp {
    decoder: WebPDecoder<Cursor<Vec<u8>>>,
    pub w: u32,
    pub h: u32,
    pub moving: bool,
    ended: bool,
}

impl Webp {
    /// None when it is not a WebP. The error E_FAIL: it is damaged, or of a kind not known here.
    pub fn open(path: &str, most: usize) -> Option<Result<Webp>> {
        if kind(&head(path).ok()?) != Kind::Webp {
            return None;
        }
        Some(Self::of(path, most))
    }

    fn of(path: &str, most: usize) -> Result<Webp> {
        if std::fs::metadata(path)?.len() > most as u64 {
            return Err(too_large());
        }
        let bytes = std::fs::read(path).map_err(|e| if e.kind() == ErrorKind::OutOfMemory { no_room() } else { e.into() })?;
        let largest = largest_inside(&bytes);
        let decoder = catch_unwind(AssertUnwindSafe(|| WebPDecoder::new(Cursor::new(bytes)))).ok().and_then(|made| made.ok()).ok_or(E_FAIL)?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        let area = w as u64 * h as u64;
        if area * 4 > most as u64 {
            return Err(too_large());
        }
        // A frame larger than the whole picture: made wrong, maybe on purpose.
        if largest > area {
            return Err(E_FAIL.into());
        }
        let moving = decoder.is_animated();
        Ok(Webp { decoder, w, h, moving, ended: false })
    }

    /// The next frame as a whole picture in premultiplied BGRA pixels, and how long it stays (ms). None after the last.
    pub fn next(&mut self) -> Result<Option<(Vec<u8>, u32)>> {
        if self.ended || (self.moving && self.decoder.num_frames() == 0) {
            return Ok(None);
        }
        let area = self.w as usize * self.h as usize;
        // The decoder's own work needs about this much for a moment, and ends the process when it cannot have
        // it: so that is tried here first.
        drop(zeroed_room(area * 14)?);
        let mut px = zeroed(area * 4)?;
        let alpha = self.decoder.has_alpha();
        let part = &mut px[..area * if alpha { 4 } else { 3 }];
        let decoder = &mut self.decoder;
        let moving = self.moving;
        let done = catch_unwind(AssertUnwindSafe(|| if moving { decoder.read_frame(part) } else { decoder.read_image(part).map(|()| 0) }));
        let delay = match done {
            Ok(Ok(delay)) => delay,
            Ok(Err(image_webp::DecodingError::NoMoreFrames)) => {
                self.ended = true;
                return Ok(None);
            }
            _ => {
                self.ended = true;
                return Err(E_FAIL.into());
            }
        };
        self.ended = !moving;
        if alpha {
            premultiply(&mut px);
        } else {
            spread(&mut px, area);
        }
        // Very short times are shown as a tenth of a second, as browsers do.
        Ok(Some((px, if delay <= 10 { 100 } else { delay })))
    }
}

/// Room for `len` bytes, untouched, or an error when there is none.
fn zeroed_room(len: usize) -> Result<Vec<u8>> {
    let mut room = Vec::new();
    room.try_reserve_exact(len).map_err(|_| no_room())?;
    Ok(room)
}

/// RGBA to premultiplied BGRA.
fn premultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        let by = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        (p[0], p[1], p[2]) = (by(p[2]), by(p[1]), by(p[0]));
    }
}

/// The RGB pixels at the start of `px` to BGRA pixels in all of it.
fn spread(px: &mut [u8], area: usize) {
    for i in (0..area).rev() {
        let (r, g, b) = (px[i * 3], px[i * 3 + 1], px[i * 3 + 2]);
        px[i * 4..i * 4 + 4].copy_from_slice(&[b, g, r, 255]);
    }
}

/// The most pixels that any of the pictures in a WebP file says it has. The decoder makes room for them before
/// it holds them against the size of the whole.
fn largest_inside(b: &[u8]) -> u64 {
    fn walk(b: &[u8], mut at: usize, end: usize, deep: bool) -> u64 {
        let mut most = 0;
        while let Some(h) = b.get(at..at + 8).filter(|_| at + 8 <= end) {
            let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
            let body = b.get(at + 8..).unwrap_or(&[]);
            let area = match &h[..4] {
                b"VP8 " if body.len() >= 10 => {
                    let side = |i: usize| (u16::from_le_bytes([body[i], body[i + 1]]) & 0x3FFF) as u64;
                    side(6) * side(8)
                }
                b"VP8L" if body.len() >= 5 => {
                    let bits = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
                    ((bits & 0x3FFF) + 1) as u64 * ((bits >> 14 & 0x3FFF) + 1) as u64
                }
                b"ANMF" if !deep => walk(b, at + 24, (at + 8).saturating_add(size).min(b.len()), true),
                _ => 0,
            };
            most = most.max(area);
            at = (at + 8).saturating_add(size).saturating_add(size & 1);
        }
        most
    }
    walk(b, 12, b.len(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_content() {
        let ftyp = |brands: &str| [&(8 + brands.len() as u32).to_be_bytes()[..], b"ftyp", brands.as_bytes()].concat();
        for (bytes, want) in [
            (vec![0xFF, 0xD8, 0xFF, 0xE0], Kind::Jpeg),
            (b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(), Kind::Webp),
            (b"RIFF\x10\0\0\0AVI LIST".to_vec(), Kind::Video),
            (ftyp("avif\0\0\0\0mif1miaf"), Kind::Avif),
            (ftyp("mif1\0\0\0\0avifmiaf"), Kind::Avif),
            (ftyp("heic\0\0\0\0mif1heic"), Kind::Heic),
            (ftyp("isom\0\0\x02\0isomiso2mp41"), Kind::Video),
            (b"\0\0\0\x0CJXL \r\n\x87\n".to_vec(), Kind::Jxl),
            (vec![0xFF, 0x0A, 1], Kind::Jxl),
            (vec![0, 0, 1, 0, 1, 0], Kind::Icon),
            (b"\x89PNG\r\n".to_vec(), Kind::Known),
            (b"<?xml version=\"1.0\"?>\n<svg xmlns=".to_vec(), Kind::Svg),
            (b"hello, this is text".to_vec(), Kind::Unknown),
            (b"".to_vec(), Kind::Unknown),
            (b"\0\0\0\0ftyp".to_vec(), Kind::Video),
        ] {
            assert_eq!(kind(&bytes), want, "{bytes:?}");
        }
    }

    #[test]
    fn the_largest_icon_is_shown() {
        let entry = |side: u8, bits: u8| [side, side, 0, 0, 1, 0, bits, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let file = |entries: &[[u8; 16]]| [&[0, 0, 1, 0, entries.len() as u8, 0][..], &entries.concat()].concat();
        assert_eq!(largest_icon(&file(&[entry(16, 32), entry(48, 8), entry(48, 32), entry(32, 32)])), 2);
        assert_eq!(largest_icon(&file(&[entry(128, 32), entry(0, 32)])), 1);
        assert_eq!(largest_icon(&[0, 0, 1, 0, 9, 0]), 0);
    }

    #[test]
    fn webp_pixels_become_ours() {
        let mut px = [200, 100, 0, 255, 200, 100, 0, 128, 9, 9, 9, 0];
        premultiply(&mut px);
        assert_eq!(px, [0, 100, 200, 255, 0, 50, 100, 128, 0, 0, 0, 0]);
        let mut px = [1, 2, 3, 4, 5, 6, 0, 0];
        spread(&mut px, 2);
        assert_eq!(px, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    /// Two frames, 4 x 2: the first full and red, the second a green 2 x 2 part on its right.
    fn moving() -> Vec<u8> {
        let still = |w: u32, h: u32, rgb: [u8; 3]| {
            let mut out = Vec::new();
            image_webp::WebPEncoder::new(&mut out).encode(&rgb.repeat((w * h) as usize), w, h, image_webp::ColorType::Rgb8).unwrap();
            out[12..].to_vec()
        };
        let chunk = |name: &[u8; 4], body: &[u8]| [&name[..], &(body.len() as u32).to_le_bytes(), body, if body.len() % 2 == 1 { &[0] } else { &[] }].concat();
        let frame = |x: u8, w: u8, h: u8, delay: u8, image: Vec<u8>| chunk(b"ANMF", &[&[x / 2, 0, 0, 0, 0, 0, w - 1, 0, 0, h - 1, 0, 0, delay, 0, 0, 0][..], &image].concat());
        let body = [
            b"WEBP".to_vec(),
            chunk(b"VP8X", &[0x12, 0, 0, 0, 3, 0, 0, 1, 0, 0]),
            chunk(b"ANIM", &[0; 6]),
            frame(0, 4, 2, 5, still(4, 2, [255, 0, 0])),
            frame(2, 2, 2, 70, still(2, 2, [0, 255, 0])),
        ]
        .concat();
        chunk(b"RIFF", &body)
    }

    fn file(name: &str, bytes: &[u8]) -> String {
        let path = std::env::temp_dir().join(format!("potatodeck-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn a_moving_webp_gives_whole_frames() {
        // Its name says something else.
        let path = file("moving.png", &moving());
        let mut webp = Webp::open(&path, 1 << 20).unwrap().unwrap();
        assert_eq!((webp.w, webp.h, webp.moving, moving_webp(&path)), (4, 2, true, true));
        let (red, green) = ([0, 0, 255, 255], [0, 255, 0, 255]);
        assert_eq!(webp.next().unwrap(), Some((red.repeat(8), 100)));
        assert_eq!(webp.next().unwrap(), Some(([red, red, green, green].concat().repeat(2), 70)));
        assert_eq!(webp.next().unwrap(), None);
        assert!(Webp::open(&path, 31).unwrap().is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_broken_webp_is_an_error_and_no_more() {
        let whole = moving();
        for n in 0..whole.len() {
            let mut cut = whole.clone();
            cut.truncate(n);
            let mut other = whole.clone();
            other[n] ^= 0xFF;
            for (k, bytes) in [cut, other].into_iter().enumerate() {
                let path = file(&format!("broken{k}.webp"), &bytes);
                if let Some(Ok(mut webp)) = Webp::open(&path, 1 << 20) {
                    while let Ok(Some(_)) = webp.next() {}
                }
                std::fs::remove_file(path).unwrap();
            }
        }
        // A picture inside that says it is far larger than the whole.
        let mut huge = whole.clone();
        let at = huge.windows(4).position(|w| w == b"VP8L").unwrap();
        huge[at + 9..at + 13].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x0F]);
        assert_eq!(largest_inside(&huge), 16384 * 16384);
        let path = file("huge.webp", &huge);
        assert_eq!(Webp::open(&path, 1 << 20).unwrap().err().map(|e| e.code()), Some(E_FAIL));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn it_says_why() {
        let failed = Error::from(E_FAIL);
        assert_eq!(why(r"C:\no such folder\x.png", &failed), Reason::Missing);
        assert_eq!(why(&std::env::temp_dir().to_string_lossy(), &failed), Reason::NoPicture);
        for (name, bytes, code, want) in [
            ("why0.png", &b""[..], E_FAIL, Reason::Empty),
            ("why1.png", b"some text", E_FAIL, Reason::NoPicture),
            ("why2.jpg", b"\x89PNG\r\n\x1A\n", E_FAIL, Reason::Damaged),
            ("why3.png", b"\0\0\0\x14ftypavif\0\0\0\0avif", HRESULT(0x88982F50u32 as i32), Reason::NoAvif),
            ("why4.png", b"\0\0\0\x14ftypheic\0\0\0\0heic", HRESULT(0xC00D5212u32 as i32), Reason::NoHeic),
            ("why5.png", b"\0\0\0\x14ftypavif\0\0\0\0avif", E_FAIL, Reason::Damaged),
        ] {
            let path = file(name, bytes);
            assert_eq!(why(&path, &Error::from(code)), want, "{name}");
            std::fs::remove_file(path).unwrap();
        }
    }
}
