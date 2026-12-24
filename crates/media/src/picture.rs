//! Pictures and GIFs from files, read and written with the codecs of Windows.
use crate::{gpu::Size, mf};
use std::{io, path::Path};
use windows::{
    core::{w, Interface, Result, GUID, PCWSTR},
    Win32::{
        Foundation::GENERIC_READ,
        Graphics::Imaging::*,
        System::Com::{CoCreateInstance, StructuredStorage::PROPVARIANT, CLSCTX_INPROC_SERVER, STREAM_SEEK_SET},
    },
};

/// Largest side of a picture that is put on a video. Larger ones are made smaller.
const LARGEST: u32 = 1920;
/// Most memory for all frames of a GIF
const MEMORY: usize = 512 << 20;

/// Rows of blue, green, red and alpha, the colours already multiplied with alpha
pub struct Image {
    pub size: Size,
    pub data: Vec<u8>,
    /// Seconds from the start of the GIF to the end of this frame
    pub until: f64,
}

fn factory() -> Result<IWICImagingFactory> {
    // SAFETY: plain creation.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Every frame of a GIF, or the one picture of anything else
pub fn read(path: &Path) -> io::Result<Vec<Image>> {
    // SAFETY: plain calls on objects owned here, and every buffer has the size that is given along.
    unsafe {
        let f = factory()?;
        let d = f.CreateDecoderFromFilename(&mf::address(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let count = d.GetFrameCount()?;
        if d.GetContainerFormat()? != GUID_ContainerFormatGif || count < 2 {
            let frame = d.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let scale = (LARGEST as f64 / w.max(h).max(1) as f64).min(1.0);
            let size = (((w as f64 * scale) as u32).max(1), ((h as f64 * scale) as u32).max(1));
            let small = f.CreateBitmapScaler()?;
            small.Initialize(&frame, size.0, size.1, WICBitmapInterpolationModeFant)?;
            return Ok(vec![Image {
                size,
                data: pixels(&f, &small.cast()?, size)?,
                until: f64::INFINITY,
            }]);
        }
        gif(&f, &d, count)
    }
}

/// # Safety
/// `size` must be the size of `source`.
unsafe fn pixels(f: &IWICImagingFactory, source: &IWICBitmapSource, size: Size) -> Result<Vec<u8>> {
    let c = f.CreateFormatConverter()?;
    c.Initialize(
        source,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )?;
    let mut data = vec![0; size.0 as usize * size.1 as usize * 4];
    c.CopyPixels(std::ptr::null(), size.0 * 4, &mut data)?;
    Ok(data)
}

/// The frames of a GIF only hold what changes, so they are laid over each other here.
unsafe fn gif(f: &IWICImagingFactory, d: &IWICBitmapDecoder, count: u32) -> io::Result<Vec<Image>> {
    let number = |m: &IWICMetadataQueryReader, name: PCWSTR| -> Option<u32> {
        let mut v = PROPVARIANT::default();
        m.GetMetadataByName(name, &mut v).ok()?;
        u32::try_from(&v).ok().or_else(|| u16::try_from(&v).ok().map(u32::from))
    };
    let whole = d.GetMetadataQueryReader()?;
    let size = (
        number(&whole, w!("/logscrdesc/Width")).unwrap_or(0),
        number(&whole, w!("/logscrdesc/Height")).unwrap_or(0),
    );
    let (w, h) = (size.0 as usize, size.1 as usize);
    if w == 0 || h == 0 || w * h * 4 * count as usize > MEMORY {
        return Err(io::Error::other("this GIF is too large"));
    }
    let mut canvas = vec![0u8; w * h * 4];
    let (mut out, mut time) = (vec![], 0.0);
    for i in 0..count {
        let frame = d.GetFrame(i)?;
        let m = frame.GetMetadataQueryReader()?;
        let (mut fw, mut fh) = (0, 0);
        frame.GetSize(&mut fw, &mut fh)?;
        let (left, top) = (
            number(&m, w!("/imgdesc/Left")).unwrap_or(0) as usize,
            number(&m, w!("/imgdesc/Top")).unwrap_or(0) as usize,
        );
        let part = pixels(f, &frame.cast()?, (fw, fh))?;
        let after = canvas_after(&m, number);
        let before = (after == 3).then(|| canvas.clone());
        let wide = (fw as usize).min(w.saturating_sub(left));
        let rows = || (0..(fh as usize).min(h.saturating_sub(top))).map(|y| ((y + top) * w + left) * 4..((y + top) * w + left + wide) * 4);
        for (y, row) in rows().enumerate() {
            let from = &part[y * fw as usize * 4..][..wide * 4];
            for (to, from) in canvas[row].as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
                if from[3] != 0 {
                    to.copy_from_slice(from);
                }
            }
        }
        // Browsers show frames without a length for a tenth of a second.
        let length = match number(&m, w!("/grctlext/Delay")).unwrap_or(0) {
            0 | 1 => 0.1,
            n => n as f64 / 100.0,
        };
        time += length;
        out.push(Image {
            size,
            data: canvas.clone(),
            until: time,
        });
        match (after, before) {
            (2, _) => rows().for_each(|r| canvas[r].fill(0)),
            (3, Some(b)) => canvas = b,
            _ => {}
        }
    }
    Ok(out)
}

/// What happens to a frame of a GIF when its time is over: 2 takes it away, 3 brings back what was there before.
fn canvas_after(m: &IWICMetadataQueryReader, number: impl Fn(&IWICMetadataQueryReader, PCWSTR) -> Option<u32>) -> u32 {
    let mut v = PROPVARIANT::default();
    // This one is a single byte, which the numbers above do not cover.
    // SAFETY: the value lives through the call, and its type is checked before it is read.
    unsafe {
        if m.GetMetadataByName(w!("/grctlext/Disposal"), &mut v).is_ok() {
            let v = &v.Anonymous.Anonymous;
            if v.vt == windows::Win32::System::Variant::VT_UI1 {
                return v.Anonymous.bVal as u32;
            }
        }
    }
    number(m, w!("/grctlext/Disposal")).unwrap_or(0)
}

/// `data` are rows of red, green, blue and alpha, as a page gives them. Returns a PNG file.
pub fn png((w, h): Size, data: &[u8]) -> io::Result<Vec<u8>> {
    if w == 0 || h == 0 || data.len() != w as usize * h as usize * 4 {
        return Err(io::Error::other("the picture is not whole"));
    }
    // Video is never transparent, and without alpha the file is smaller.
    let rows: Vec<u8> = data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    // SAFETY: plain calls on objects owned here, and the buffers have the sizes that are given along.
    unsafe {
        let f = factory()?;
        let stream = windows::Win32::UI::Shell::SHCreateMemStream(None).ok_or_else(|| io::Error::other("no memory"))?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null::<GUID>())?;
        e.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        e.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(|| io::Error::other("no picture"))?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        frame.WritePixels(h, w * 3, &rows)?;
        frame.Commit()?;
        e.Commit()?;
        let mut end = 0;
        stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_CUR, Some(&mut end))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut out = vec![0; end as usize];
        let mut n = 0;
        stream.Read(out.as_mut_ptr().cast(), end as u32, Some(&mut n)).ok()?;
        out.truncate(n as usize);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two frames of 4 by 2: red everywhere for 0.2 s, then blue in the right half for 0.5 s. LZW with clear codes only.
    fn gif_file() -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend([4, 0, 2, 0, 0x91, 0, 0]);
        b.extend([255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0, 0]);
        for (left, wide, colour, delay) in [(0u8, 4u8, 0u32, 20u8), (2, 2, 1, 50)] {
            b.extend([0x21, 0xf9, 4, 4, delay, 0, 0, 0]);
            b.extend([0x2c, left, 0, 0, 0, wide, 0, 2, 0, 0, 2]);
            // Codes of 3 bits: clear before each pixel, so the code size never grows
            let (mut bits, mut n) = (0u64, 0);
            let mut put = |v: u32| {
                bits |= (v as u64) << n;
                n += 3;
            };
            for _ in 0..wide as u32 * 2 {
                put(4);
                put(colour);
            }
            put(5);
            let bytes = &bits.to_le_bytes()[..(n as usize).div_ceil(8)];
            b.push(bytes.len() as u8);
            b.extend(bytes);
            b.push(0);
        }
        b.push(0x3b);
        b
    }

    #[test]
    fn a_gif_is_put_together_and_a_png_comes_back() {
        crate::start().unwrap();
        let top = std::env::temp_dir().join(format!("rustysteel-gif-{}", std::process::id()));
        let folder = top.join("a".repeat(120)).join("b".repeat(120)); // longer than what Windows once allowed
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("a.gif");
        std::fs::write(&path, gif_file()).unwrap();
        let g = read(&path).unwrap();
        assert_eq!((g.len(), g[0].size), (2, (4, 2)));
        assert!((g[0].until - 0.2).abs() < 1e-9 && (g[1].until - 0.7).abs() < 1e-9);
        let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
        assert_eq!(g[0].data, red.repeat(8));
        assert_eq!(g[1].data, [red, red, blue, blue, red, red, blue, blue].concat());

        let data: Vec<u8> = (0..6u8).flat_map(|i| [i * 40, 255 - i, i, 255]).collect();
        std::fs::write(&path, png((3, 2), &data).unwrap()).unwrap();
        let p = read(&path).unwrap();
        assert_eq!((p.len(), p[0].size), (1, (3, 2)));
        assert_eq!(p[0].data, data.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect::<Vec<_>>());
        assert!(png((3, 3), &data).is_err());
        std::fs::remove_dir_all(top).unwrap();
    }
}
