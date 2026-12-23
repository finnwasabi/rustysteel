//! Puts pictures over each other with Direct2D on the same card: clips that blend, and texts, pictures and GIFs on a clip.
use crate::{
    gpu::{self, Path, Scaler, Size},
    picture,
};
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};
use windows::{
    core::{Interface, Result},
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        Direct3D11::*,
        Dxgi::{Common::*, IDXGIDevice, IDXGISurface},
    },
};

/// A picture on a clip. Texts are pictures too: the page draws them, so that the file looks like the page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sticker {
    pub path: PathBuf,
    /// Seconds in the clip, not in the video
    pub from: f64,
    pub to: f64,
    /// Middle, and width, as parts of the video from 0 to 1
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

struct Placed {
    piece: usize,
    sticker: Sticker,
    frames: Vec<(ID2D1Bitmap1, f64)>,
    size: Size,
}

pub struct Painter {
    ctx: ID2D1DeviceContext,
    size: Size,
    canvas: ID3D11Texture2D,
    canvas_bitmap: ID2D1Bitmap1,
    layers: Vec<(ID3D11Texture2D, ID2D1Bitmap1)>,
    stickers: Vec<Placed>,
    to_video: Path,
}

/// A piece that is seen: its number, how strong, and the second of its clip
pub type Seen = (usize, f32, f64);

fn bitmap_format(alpha: D2D1_ALPHA_MODE, options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: alpha,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    }
}

impl Painter {
    /// `stickers` come with the number of their piece.
    pub fn new<'a>(
        dev: &ID3D11Device,
        scaler: &Scaler,
        size: Size,
        fps: u32,
        stickers: impl Iterator<Item = (usize, &'a Sticker)>,
    ) -> io::Result<Self> {
        // SAFETY: every object belongs to the same device and lives as long as this one. Pictures have as many bytes as their size.
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let ctx = factory
                .CreateDevice(&dev.cast::<IDXGIDevice>()?)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let layer = |options| -> Result<(ID3D11Texture2D, ID2D1Bitmap1)> {
                let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
                let t = gpu::texture(dev, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, bind, 0)?;
                let b = ctx.CreateBitmapFromDxgiSurface(&t.cast::<IDXGISurface>()?, Some(&bitmap_format(D2D1_ALPHA_MODE_IGNORE, options)))?;
                Ok((t, b))
            };
            let (canvas, canvas_bitmap) = layer(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
            let layers = vec![layer(D2D1_BITMAP_OPTIONS_NONE)?, layer(D2D1_BITMAP_OPTIONS_NONE)?];
            let mut placed = vec![];
            for (piece, s) in stickers {
                let images = picture::read(&s.path).map_err(|e| io::Error::other(format!("{}: {e}", s.path.display())))?;
                let of = |i: &picture::Image| -> Result<(ID2D1Bitmap1, f64)> {
                    let (width, height) = i.size;
                    let format = bitmap_format(D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
                    let b = ctx.CreateBitmap(D2D_SIZE_U { width, height }, Some(i.data.as_ptr().cast()), width * 4, &format)?;
                    Ok((b, i.until))
                };
                placed.push(Placed {
                    piece,
                    sticker: s.clone(),
                    size: images[0].size,
                    frames: images.iter().map(of).collect::<Result<_>>()?,
                });
            }
            let to_video = scaler.path((size, gpu::RGB), (size, gpu::VIDEO), fps, true)?;
            scaler.place(&to_video, None, &gpu::fit(size, size));
            Ok(Self {
                ctx,
                size,
                canvas,
                canvas_bitmap,
                layers,
                stickers: placed,
                to_video,
            })
        }
    }

    fn shown<'a>(&'a self, (piece, strength, time): &'a Seen) -> impl Iterator<Item = (&'a Placed, f32, f64)> {
        let on = move |p: &&Placed| p.piece == *piece && p.sticker.from <= *time && *time < p.sticker.to;
        self.stickers.iter().filter(on).map(|p| (p, *strength, *time - p.sticker.from))
    }

    /// Whether there is anything to paint on this piece now
    pub fn paints(&self, seen: &Seen) -> bool {
        self.shown(seen).next().is_some()
    }

    /// Where the scaler puts a picture before it is painted
    pub fn layer(&self, i: usize) -> &ID3D11Texture2D {
        &self.layers[i].0
    }

    /// Paints the layers over black, each with its stickers, and hands the result to the encoder.
    pub fn paint(&self, scaler: &Scaler, seen: &[Seen], to: (&ID3D11Texture2D, u32)) -> Result<()> {
        // SAFETY: drawing calls between BeginDraw and EndDraw on objects of this context.
        unsafe {
            let c = &self.ctx;
            c.SetTarget(&self.canvas_bitmap);
            c.BeginDraw();
            c.Clear(Some(&D2D1_COLOR_F {
                a: 1.0,
                ..Default::default()
            }));
            for (seen, layer) in seen.iter().zip(&self.layers) {
                c.DrawBitmap(&layer.1, None, seen.1, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
                for (p, strength, time) in self.shown(seen) {
                    let length = p.frames.last().map_or(0.0, |f| f.1);
                    let time = if length.is_finite() { time % length } else { 0.0 };
                    let Some(frame) = p.frames.iter().find(|f| time < f.1) else { continue };
                    let (w, h) = (self.size.0 as f32, self.size.1 as f32);
                    let half = (p.sticker.width * w / 2.0, p.sticker.width * w / 2.0 * p.size.1 as f32 / p.size.0 as f32);
                    let (x, y) = (p.sticker.x * w, p.sticker.y * h);
                    let place = D2D_RECT_F {
                        left: x - half.0,
                        top: y - half.1,
                        right: x + half.0,
                        bottom: y + half.1,
                    };
                    c.DrawBitmap(&frame.0, Some(&place), strength, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                }
            }
            c.EndDraw(None, None)?;
            c.SetTarget(None::<&ID2D1Image>);
        }
        scaler.run(&self.to_video, (&self.canvas, 0), to)
    }
}
