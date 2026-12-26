//! Pictures for Photos and Capture, through Windows' own codecs (WIC): whatever the PC can open,
//! HEIC, AVIF and camera raw included once their extension is installed. Decoding happens on a
//! worker thread; an [`Image`] is plain pixels and goes anywhere.
use anyhow::{Context, Result, ensure};
use glaze_ui::Image;
use std::{path::Path, time::Duration};
use windows::{
    Win32::{
        Foundation::{
            GENERIC_READ, HANDLE, HWND, SIZE, WINCODEC_ERR_COMPONENTNOTFOUND,
            WINCODEC_ERR_UNKNOWNIMAGEFORMAT,
        },
        Graphics::{Gdi::*, Imaging::*},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                StructuredStorage::PROPVARIANT,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
        UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
            SIIGBF, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
        },
    },
    core::{HSTRING, Interface, PCWSTR, w},
};

/// Above this many pixels a picture opens at a reduced size, so one panorama can't take all the
/// memory. [`Picture::size`] still says how large the file is.
pub const MAX_PIXELS: u64 = 48_000_000;

/// The file name endings Photos lists in a folder. Opening one directly tries any codec.
pub const ENDINGS: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "webp", "gif", "heic", "heif", "avif", "bmp", "tif", "tiff", "ico",
    "dng", "cr2", "cr3", "nef", "arw", "jxl",
];

/// Whether a file's name says it is a picture.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ENDINGS.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

/// A decoded file, upright and in sRGB.
pub struct Picture {
    /// The pixels, at most [`MAX_PIXELS`] of them, or as many as were asked for.
    pub image: Image,
    /// The file's own size, upright.
    pub size: (u32, u32),
    /// What the camera wrote about it.
    pub details: Details,
}

/// What a camera writes into a photo. Everything is optional: most pictures have none of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub camera: Option<String>,
    pub aperture: Option<f64>,
    pub exposure: Option<f64>,
    pub iso: Option<u16>,
    pub focal: Option<f64>,
}

fn factory() -> Result<IWICImagingFactory> {
    // SAFETY: joins this thread to COM (a second call is harmless) and makes the codec factory.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
            .context("Windows' picture codecs")
    }
}

/// Camera information for library search, without decoding any pixels.
pub fn metadata(path: &Path) -> Result<Details> {
    let wic = factory()?;
    // SAFETY: the read-only decoder owns the frame through the query.
    unsafe {
        let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        Ok(details(&decoder.GetFrame(0)?.GetMetadataQueryReader()?))
    }
}

/// Opens a file whole.
pub fn open(path: &Path) -> Result<Picture> {
    open_within(path, MAX_PIXELS)
}

/// Opens a file with at most `most` pixels: a larger one is decoded smaller from the start, where
/// its codec can.
pub fn open_within(path: &Path, most: u64) -> Result<Picture> {
    let wic = factory()?;
    // SAFETY: a read-only decoder over a name that outlives the call.
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|error| explain(path, &error))?;
    // SAFETY: the decoder and its frame live through the calls below.
    let frame = unsafe { decoder.GetFrame(0)? };
    decode(&wic, &frame, most)
}

/// A picture from a stream, such as another app's output.
pub fn read(mut from: impl std::io::Read) -> Result<Image> {
    let mut bytes = Vec::new();
    from.read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty(), "no picture arrived");
    let wic = factory()?;
    // SAFETY: the stream reads `bytes`, which outlives it and everything decoded from it.
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(&bytes)?;
        let decoder =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        Ok(decode(&wic, &decoder.GetFrame(0)?, MAX_PIXELS)?.image)
    }
}

fn explain(path: &Path, error: &windows::core::Error) -> anyhow::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // Windows always knows these, so a refusal means the file isn't one.
    let always = ["jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "ico"];
    let known = path.extension().is_some_and(|e| always.iter().any(|a| e.eq_ignore_ascii_case(a)));
    match error.code() {
        WINCODEC_ERR_COMPONENTNOTFOUND | WINCODEC_ERR_UNKNOWNIMAGEFORMAT if known => {
            anyhow::anyhow!("{name} is damaged or isn't really a picture.")
        }
        WINCODEC_ERR_COMPONENTNOTFOUND | WINCODEC_ERR_UNKNOWNIMAGEFORMAT => anyhow::anyhow!(
            "Windows has no codec for {name}. The Microsoft Store has extensions for HEIC, AVIF and camera raw."
        ),
        _ => anyhow::anyhow!("{name} can't be opened: {}", error.message()),
    }
}

fn decode(wic: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, most: u64) -> Result<Picture> {
    // SAFETY: every WIC object here belongs to this call; sizes and buffers match.
    unsafe {
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        ensure!(w > 0 && h > 0, "the picture is empty");
        let meta = frame.GetMetadataQueryReader().ok();
        let turn = turn(meta.as_ref().and_then(|m| field::<u16>(m, w!("System.Photo.Orientation"))));
        let mut source: IWICBitmapSource = frame.cast()?;
        let pixels = u64::from(w) * u64::from(h);
        if pixels > most {
            let k = (most as f64 / pixels as f64).sqrt();
            let (iw, ih) = ((f64::from(w) * k) as u32, (f64::from(h) * k) as u32);
            let scaler = wic.CreateBitmapScaler()?;
            scaler.Initialize(&source, iw.max(1), ih.max(1), WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
        source = srgb(wic, frame, &source).unwrap_or(source);
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        source = converter.cast()?;
        if turn != WICBitmapTransformRotate0 {
            // The rotator reads by pixel, so it needs the decoded picture rather than the codec.
            let kept = wic.CreateBitmapFromSource(&source, WICBitmapCacheOnLoad)?;
            let rotator = wic.CreateBitmapFlipRotator()?;
            rotator.Initialize(&kept, turn)?;
            source = rotator.cast()?;
        }
        let sideways = turn.0 & 1 == 1;
        Ok(Picture {
            image: pixels_of(&source)?,
            size: if sideways { (h, w) } else { (w, h) },
            details: meta.map(|m| details(&m)).unwrap_or_default(),
        })
    }
}

/// EXIF orientation 1..=8 as WIC's clockwise turn, with its mirror.
fn turn(orientation: Option<u16>) -> WICBitmapTransformOptions {
    let (rotate, flip) = match orientation {
        Some(2) => (WICBitmapTransformRotate0, true),
        Some(3) => (WICBitmapTransformRotate180, false),
        Some(4) => (WICBitmapTransformRotate180, true),
        Some(5) => (WICBitmapTransformRotate270, true),
        Some(6) => (WICBitmapTransformRotate90, false),
        Some(7) => (WICBitmapTransformRotate90, true),
        Some(8) => (WICBitmapTransformRotate270, false),
        _ => (WICBitmapTransformRotate0, false),
    };
    if flip {
        WICBitmapTransformOptions(rotate.0 | WICBitmapTransformFlipHorizontal.0)
    } else {
        rotate
    }
}

/// A phone's wide colours as this window shows them. `None` when the file has no profile, or
/// already says sRGB.
unsafe fn srgb(
    wic: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    source: &IWICBitmapSource,
) -> Option<IWICBitmapSource> {
    // SAFETY: contexts and the transform stay alive as long as the source that uses them.
    unsafe {
        let own = wic.CreateColorContext().ok()?;
        let mut count = 0;
        frame
            .GetColorContexts(&mut [Some(own.clone())], &mut count)
            .ok()?;
        if count == 0
            || own.GetType().ok()? == WICColorContextExifColorSpace
                && own.GetExifColorSpace().ok()? == 1
        {
            return None;
        }
        let ours = wic.CreateColorContext().ok()?;
        ours.InitializeFromExifColorSpace(1).ok()?;
        let transform = wic.CreateColorTransformer().ok()?;
        transform
            .Initialize(source, &own, &ours, &GUID_WICPixelFormat32bppBGRA)
            .ok()?;
        transform.cast().ok()
    }
}

unsafe fn pixels_of(source: &IWICBitmapSource) -> Result<Image> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: the buffer is exactly the rows asked for.
    unsafe {
        source.GetSize(&mut width, &mut height)?;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        source.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok(Image {
            width,
            height,
            pixels,
        })
    }
}

fn field<T: for<'a> TryFrom<&'a PROPVARIANT>>(
    meta: &IWICMetadataQueryReader,
    name: PCWSTR,
) -> Option<T> {
    let mut value = PROPVARIANT::default();
    // SAFETY: a literal name and a local the variant owns.
    unsafe { meta.GetMetadataByName(name, &mut value) }.ok()?;
    T::try_from(&value).ok()
}

fn details(meta: &IWICMetadataQueryReader) -> Details {
    let string = |name| {
        field::<windows::core::BSTR>(meta, name)
            .map(|s| s.to_string().trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    let maker = string(w!("System.Photo.CameraManufacturer"));
    let model = string(w!("System.Photo.CameraModel"));
    Details {
        // Most models already start with their maker's name.
        camera: match (maker, model) {
            (Some(maker), Some(model)) => {
                let first = maker.split(' ').next().unwrap_or_default().to_lowercase();
                Some(if model.to_lowercase().starts_with(&first) {
                    model
                } else {
                    format!("{maker} {model}")
                })
            }
            (maker, model) => model.or(maker),
        },
        aperture: field(meta, w!("System.Photo.FNumber")),
        exposure: field(meta, w!("System.Photo.ExposureTime")),
        iso: field(meta, w!("System.Photo.ISOSpeed")),
        focal: field(meta, w!("System.Photo.FocalLength")),
    }
}

/// One step of an animated GIF or WebP, whole.
pub struct Step {
    pub image: Image,
    pub shown: Duration,
}

/// The steps of an animated GIF, up to `budget` bytes of pixels. Empty for a still picture.
pub fn steps(path: &Path, budget: usize) -> Result<Vec<Step>> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
    {
        return Ok(Vec::new());
    }
    let wic = factory()?;
    // SAFETY: a read-only decoder; every frame's buffer matches its own size.
    unsafe {
        let decoder = wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let count = decoder.GetFrameCount()?;
        if count < 2 {
            return Ok(Vec::new());
        }
        let whole = decoder.GetMetadataQueryReader()?;
        let width = u32::from(field::<u16>(&whole, w!("/logscrdesc/Width")).unwrap_or(0));
        let height = u32::from(field::<u16>(&whole, w!("/logscrdesc/Height")).unwrap_or(0));
        let bytes = width as usize * height as usize * 4;
        if bytes == 0 || bytes * count as usize > budget {
            return Ok(Vec::new());
        }
        let mut canvas = Image {
            width,
            height,
            pixels: vec![0; bytes],
        };
        let mut steps = Vec::with_capacity(count as usize);
        for index in 0..count {
            let frame = decoder.GetFrame(index)?;
            let meta = frame.GetMetadataQueryReader()?;
            let at = |name| u32::from(field::<u16>(&meta, name).unwrap_or(0));
            let (x, y) = (at(w!("/imgdesc/Left")), at(w!("/imgdesc/Top")));
            let shown = at(w!("/grctlext/Delay")) * 10;
            let disposal = field::<u16>(&meta, w!("/grctlext/Disposal")).unwrap_or(0);
            let piece = decode(&wic, &frame, MAX_PIXELS)?.image;
            let before = (disposal == 3).then(|| canvas.clone());
            lay(&mut canvas, &piece, x, y);
            steps.push(Step {
                image: canvas.clone(),
                // Browsers show steps without a real delay at ten a second.
                shown: Duration::from_millis(u64::from(if shown < 20 { 100 } else { shown })),
            });
            match (disposal, before) {
                (2, _) => clear(&mut canvas, x, y, piece.width, piece.height),
                (_, Some(before)) => canvas = before,
                _ => {}
            }
        }
        Ok(steps)
    }
}

/// Puts the solid pixels of `piece` over `canvas` (GIF transparency is all or nothing).
fn lay(canvas: &mut Image, piece: &Image, x: u32, y: u32) {
    for row in 0..piece.height.min(canvas.height.saturating_sub(y)) {
        for column in 0..piece.width.min(canvas.width.saturating_sub(x)) {
            let from = ((row * piece.width + column) * 4) as usize;
            if piece.pixels[from + 3] != 0 {
                let to = (((y + row) * canvas.width + x + column) * 4) as usize;
                canvas.pixels[to..to + 4].copy_from_slice(&piece.pixels[from..from + 4]);
            }
        }
    }
}

fn clear(canvas: &mut Image, x: u32, y: u32, w: u32, h: u32) {
    let right = (x + w).min(canvas.width);
    for row in y..(y + h).min(canvas.height) {
        let start = ((row * canvas.width + x.min(right)) * 4) as usize;
        canvas.pixels[start..((row * canvas.width + right) * 4) as usize].fill(0);
    }
}

/// A small picture of a file, at least `side` px on its short side where the file has that many,
/// from Windows' thumbnail cache when it has one. `None` for files without a preview.
pub fn thumbnail(path: &Path, side: u32) -> Option<Image> {
    shell_image(path, side, SIIGBF_BIGGERSIZEOK | SIIGBF_THUMBNAILONLY)
}

/// The shell icon for a file, without opening a preview. Call on a worker.
pub fn icon(path: &Path, side: u32) -> Option<Image> {
    shell_image(path, side, SIIGBF_ICONONLY)
}

fn shell_image(path: &Path, side: u32, flags: SIIGBF) -> Option<Image> {
    // SAFETY: joins COM, then asks the shell for a bitmap this function owns and frees.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let size = SIZE {
            cx: side as i32,
            cy: side as i32,
        };
        let bitmap = item
            .GetImage(size, flags)
            .ok()?;
        let image = from_bitmap(bitmap);
        let _ = DeleteObject(bitmap.into());
        image
    }
}

/// Copies a GDI bitmap's pixels out. Bitmaps without any alpha are opaque.
unsafe fn from_bitmap(bitmap: HBITMAP) -> Option<Image> {
    // SAFETY: the buffer holds height rows of width BGRA pixels, as the header asks for.
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        ) == 0
        {
            return None;
        }
        let (width, height) = (info.bmWidth.max(0) as u32, info.bmHeight.unsigned_abs());
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut header = header(width, height);
        let dc = GetDC(None);
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if rows == 0 || width == 0 || height == 0 {
            return None;
        }
        if pixels.iter().skip(3).step_by(4).all(|a| *a == 0) {
            pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        Some(Image {
            width,
            height,
            pixels,
        })
    }
}

fn header(width: u32, height: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// How to write a picture. JPEG has no transparency: it goes on white.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}
impl Format {
    /// The format a file name asks for: JPEG by its endings, PNG for everything else.
    pub fn of(path: &Path) -> Self {
        let jpeg = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["jpg", "jpeg", "jfif"]
                .iter()
                .any(|known| e.eq_ignore_ascii_case(known))
        });
        if jpeg { Self::Jpeg } else { Self::Png }
    }
}

/// Writes a picture in the format its name asks for.
pub fn save(image: &Image, path: &Path) -> Result<()> {
    write(&encode(image, Format::of(path))?, path)
}

/// Writes a file beside its final name first, so a failure never leaves half of one or takes an
/// existing one with it.
pub fn write(bytes: &[u8], path: &Path) -> Result<()> {
    let folder = path.parent().context("a picture needs a folder")?;
    std::fs::create_dir_all(folder)?;
    let partial = folder.join(format!(".glaze-{}.tmp", std::process::id()));
    std::fs::write(&partial, bytes)
        .and_then(|()| std::fs::rename(&partial, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })
        .with_context(|| format!("saving {}", path.display()))
}

/// The picture's file, in memory.
pub fn encode(image: &Image, format: Format) -> Result<Vec<u8>> {
    encode_copy(image,format,0.93,None)
}

/// Whether a WebP encoder is installed, independently of the decoder.
pub fn webp_encoder() -> bool {
    // SAFETY: only a factory query, on the calling worker.
    factory().is_ok_and(|wic| unsafe { wic.CreateEncoder(&GUID_ContainerFormatWebp, std::ptr::null()).is_ok() })
}

/// Encode an upright copy. Only selected JPEG tags may survive, never a thumbnail
/// of the original, which could undo a crop or disclose a covered detail.
pub fn encode_copy(image: &Image, format: Format, quality:f32, metadata_from:Option<&Path>) -> Result<Vec<u8>> {
    use windows::Win32::System::Com::{
        STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal,
    };
    let wic = factory()?;
    let flat;
    let image = if format == Format::Jpeg {
        flat = on_white(image);
        &flat
    } else {
        image
    };
    // SAFETY: the stream owns its memory; the bitmap copies ours; sizes match their buffers.
    unsafe {
        let stream = CreateStreamOnHGlobal(Default::default(), true)?;
        let container = match format {
            Format::Png => &GUID_ContainerFormatPng,
            Format::Jpeg => &GUID_ContainerFormatJpeg,
            Format::Webp => &GUID_ContainerFormatWebp,
        };
        let encoder = wic.CreateEncoder(container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.context("a new frame")?;
        if let (Format::Jpeg | Format::Webp, Some(options)) = (format, &options) {
            use windows::Win32::System::{Com::StructuredStorage::PROPBAG2, Variant::VARIANT};
            let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
            let bag = PROPBAG2 {
                pstrName: windows::core::PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            options.Write(1, &bag, &VARIANT::from(quality.clamp(0.01,1.)))?;
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(image.width, image.height)?;
        if format == Format::Jpeg && let Some(path) = metadata_from {
            let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(path),None,GENERIC_READ,WICDecodeMetadataCacheOnDemand)?;
            if let Ok(reader) = decoder.GetFrame(0)?.GetMetadataQueryReader() {
                let writer = frame.GetMetadataQueryWriter()?;
                for (section,tags) in [
                    ("",&[271,272][..]),
                    ("/exif",&[33434,33437,34855,36867,37386,42036][..]),
                    ("/gps",&[0,1,2,3,4,5,6,7,29][..]),
                ] {
                    for tag in tags {
                        let query = HSTRING::from(format!("/app1/ifd{section}/{{ushort={tag}}}"));
                        let mut value = PROPVARIANT::default();
                        if reader.GetMetadataByName(&query,&mut value).is_ok() {
                            writer.SetMetadataByName(&query,&value)?;
                        }
                    }
                }
            }
        }
        let bitmap = wic.CreateBitmapFromMemory(
            image.width,
            image.height,
            &GUID_WICPixelFormat32bppPBGRA,
            image.width * 4,
            &image.pixels,
        )?;
        frame.WriteSource(&bitmap, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let mut bytes = vec![0u8; stat.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut got = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut got))
            .ok()?;
        ensure!(got as usize == bytes.len(), "the encoder wrote less than it said");
        Ok(bytes)
    }
}

fn on_white(image: &Image) -> Image {
    let mut flat = image.clone();
    for pixel in flat.pixels.as_chunks_mut::<4>().0 {
        let rest = 255 - pixel[3];
        for channel in pixel.iter_mut() {
            *channel = channel.saturating_add(rest);
        }
    }
    flat
}

/// Puts a picture on the clipboard: as PNG, which keeps transparency, and as the bitmap every
/// other app pastes.
pub fn copy(owner: HWND, image: &Image) -> Result<()> {
    copy_with(owner, image, &encode(image, Format::Png)?)
}

/// [`copy`] when the picture has been made a PNG already.
pub fn copy_with(owner: HWND, image: &Image, png: &[u8]) -> Result<()> {
    let flat = on_white(image);
    let mut bitmap = Vec::with_capacity(40 + flat.pixels.len());
    let mut head = header(image.width, image.height).bmiHeader;
    head.biHeight = image.height as i32; // bottom-up: some apps refuse the other way
    head.biSizeImage = flat.pixels.len() as u32;
    // SAFETY: the header is a plain struct without padding, read as its own bytes.
    bitmap.extend_from_slice(unsafe {
        std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of_val(&head))
    });
    for row in flat.pixels.chunks_exact(image.width as usize * 4).rev() {
        bitmap.extend_from_slice(row);
    }
    clipboard(owner, || {
        // SAFETY: the clipboard is open, each buffer outlives the transfer.
        unsafe {
            give(RegisterClipboardFormatW(w!("PNG")), png)?;
            give(8, &bitmap)
        }
    })
}

/// Copies Unicode text using the same retries and owner as pictures.
pub fn copy_text(owner: HWND, text:&str) -> Result<()> {
    let bytes: Vec<_> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    // SAFETY: a terminated UTF-16 buffer, transferred while the clipboard is open.
    clipboard(owner, || unsafe { give(13, &bytes) })
}

fn clipboard(owner: HWND, put:impl FnOnce()->Result<()>) -> Result<()> {
    // SAFETY: the clipboard is closed on every path; Windows owns the memory once it takes it.
    unsafe {
        let mut opened = OpenClipboard(Some(owner));
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            // Another app is reading it. That never takes long.
            std::thread::sleep(Duration::from_millis(20));
            opened = OpenClipboard(Some(owner));
        }
        opened.context("Another app is using the clipboard")?;
        let result = EmptyClipboard().map_err(Into::into).and_then(|_| put());
        let _ = CloseClipboard();
        result
    }
}

unsafe fn give(format: u32, bytes: &[u8]) -> Result<()> {
    // SAFETY: the block is as long as what is copied into it, and freed if Windows refuses it.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let at = GlobalLock(memory);
        ensure!(!at.is_null(), "no memory for the clipboard");
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
            return Err(error.into());
        }
    }
    Ok(())
}

/// Half the size, each pixel the mean of four, for drawing a large picture small without shimmer.
pub fn half(image: &Image) -> Image {
    let (width, height) = ((image.width / 2).max(1), (image.height / 2).max(1));
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    let stride = image.width as usize * 4;
    for y in 0..height as usize {
        let top = &image.pixels[(y * 2).min(image.height as usize - 1) * stride..][..stride];
        let bottom = &image.pixels[(y * 2 + 1).min(image.height as usize - 1) * stride..][..stride];
        for x in 0..width as usize {
            let left = x * 8;
            let right = (left + 4).min(stride - 4);
            for c in 0..4 {
                let sum = u16::from(top[left + c])
                    + u16::from(top[right + c])
                    + u16::from(bottom[left + c])
                    + u16::from(bottom[right + c]);
                pixels.push(((sum + 2) / 4) as u8);
            }
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}

/// A picture no larger than it needs to be to fill `w` x `h` sharply: halved while it stays at
/// least that large.
pub fn fitted(mut image: Image, w: u32, h: u32) -> Image {
    while image.width / 2 >= w.max(1) && image.height / 2 >= h.max(1) {
        image = half(&image);
    }
    image
}

/// The middle of a picture filling exactly `w` x `h`, each pixel the mean of what it covers.
pub fn cover(image: &Image, w: u32, h: u32) -> Image {
    let (iw, ih) = (f64::from(image.width), f64::from(image.height));
    let step = (iw / f64::from(w)).min(ih / f64::from(h));
    let left = (iw - f64::from(w) * step) / 2.0;
    let top = (ih - f64::from(h) * step) / 2.0;
    let span = |from: f64, at: u32, limit: u32| {
        let start = (from + f64::from(at) * step) as u32;
        let end = ((from + f64::from(at + 1) * step) as u32).clamp(start + 1, start + 64);
        start.min(limit - 1)..end.min(limit).max(start.min(limit - 1) + 1)
    };
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let rows = span(top, y, image.height);
        for x in 0..w {
            let columns = span(left, x, image.width);
            let count = (rows.len() * columns.len()) as u32;
            let mut sum = [0u32; 4];
            for row in rows.clone() {
                let start = (row * image.width + columns.start) as usize * 4;
                for pixel in image.pixels[start..start + columns.len() * 4].as_chunks::<4>().0 {
                    for (total, value) in sum.iter_mut().zip(pixel) {
                        *total += u32::from(*value);
                    }
                }
            }
            pixels.extend(sum.map(|total| ((total + count / 2) / count) as u8));
        }
    }
    Image {
        width: w,
        height: h,
        pixels,
    }
}

/// The part of a picture inside `x, y, w, h`, cut to its edges.
pub fn crop(image: &Image, x: u32, y: u32, w: u32, h: u32) -> Image {
    let (x, y) = (x.min(image.width - 1), y.min(image.height - 1));
    let (w, h) = (w.clamp(1, image.width - x), h.clamp(1, image.height - y));
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = ((row * image.width + x) * 4) as usize;
        pixels.extend_from_slice(&image.pixels[start..start + w as usize * 4]);
    }
    Image {
        width: w,
        height: h,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(w: u32, h: u32) -> Image {
        let pixels = (0..w * h)
            .flat_map(|i| {
                let on = (i % w + i / w).is_multiple_of(2);
                if on { [10, 20, 200, 255] } else { [240, 240, 240, 255] }
            })
            .collect();
        Image {
            width: w,
            height: h,
            pixels,
        }
    }

    #[test]
    fn a_saved_picture_opens_as_it_was_and_replaces_the_old_file() -> Result<()> {
        let folder = std::env::temp_dir().join(format!("glaze-picture-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let path = folder.join("one.png");
        std::fs::write(&path, b"old")?;
        let image = checks(33, 21);
        save(&image, &path)?;
        let opened = open(&path)?;
        assert_eq!(opened.size, (33, 21));
        assert_eq!(opened.image, image);
        assert_eq!(std::fs::read_dir(&folder)?.count(), 1, "no partial file stays");
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    #[test]
    fn jpeg_puts_transparency_on_white() -> Result<()> {
        let clear = Image {
            width: 8,
            height: 8,
            pixels: vec![0; 256],
        };
        let bytes = encode(&clear, Format::Jpeg)?;
        assert_eq!(&bytes[..2], [0xff, 0xd8]);
        assert!(on_white(&clear).pixels.iter().all(|c| *c == 255));
        Ok(())
    }

    #[test]
    fn halving_and_cropping_stay_inside_odd_pictures() {
        let image = checks(5, 3);
        let small = half(&image);
        assert_eq!((small.width, small.height, small.pixels.len()), (2, 1, 8));
        let corner = crop(&image, 4, 2, 10, 10);
        assert_eq!((corner.width, corner.height), (1, 1));
        assert_eq!(corner.pixels, image.pixel(4, 2));
    }

    #[test]
    fn camera_turns_map_to_the_right_way_up() {
        assert_eq!(turn(None), WICBitmapTransformRotate0);
        assert_eq!(turn(Some(6)), WICBitmapTransformRotate90);
        assert_eq!(turn(Some(8)), WICBitmapTransformRotate270);
        assert_eq!(turn(Some(3)), WICBitmapTransformRotate180);
        // 5 and 7 mirror as well: over either diagonal, so check them on real pixels.
        let image = checks(3, 2);
        let mut marked = image.clone();
        marked.pixels[..4].copy_from_slice(&[1, 2, 3, 255]); // stored top left
        for (orientation, corner) in [(5, (0, 0)), (7, (1, 2))] {
            let turned = turned(&marked, turn(Some(orientation))).unwrap();
            assert_eq!((turned.width, turned.height), (2, 3));
            assert_eq!(turned.pixel(corner.0, corner.1), [1, 2, 3, 255], "{orientation}");
        }
    }

    #[test]
    fn small_versions_keep_the_middle_and_the_colours() {
        let mut wide = checks(400, 100);
        // The outer thirds are cut away by a square, so what is there must not show.
        for (i, pixel) in wide.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = if (150..250).contains(&(i % 400)) { [40, 80, 120, 255] } else { [0, 0, 0, 255] };
        }
        let square = cover(&wide, 24, 24);
        assert_eq!((square.width, square.height), (24, 24));
        assert!(square.pixels.as_chunks::<4>().0.iter().all(|p| *p == [40, 80, 120, 255]));
        // Larger than the file is allowed too: a small icon in a large tile.
        assert_eq!(cover(&checks(5, 3), 16, 16).pixels.len(), 16 * 16 * 4);
        let fitted = fitted(checks(400, 100), 90, 20);
        assert_eq!((fitted.width, fitted.height), (100, 25));
    }

    fn turned(image: &Image, by: WICBitmapTransformOptions) -> Result<Image> {
        let wic = factory()?;
        // SAFETY: the bitmap copies the pixels, whose size matches.
        unsafe {
            let bitmap = wic.CreateBitmapFromMemory(
                image.width,
                image.height,
                &GUID_WICPixelFormat32bppPBGRA,
                image.width * 4,
                &image.pixels,
            )?;
            let rotator = wic.CreateBitmapFlipRotator()?;
            rotator.Initialize(&bitmap, by)?;
            pixels_of(&rotator.cast()?)
        }
    }
}
