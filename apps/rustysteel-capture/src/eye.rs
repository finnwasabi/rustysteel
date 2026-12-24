//! Takes the part of the picture with the kill feed and the score out of the recording, a few times a second, and reads it on a
//! thread of its own. The recording never waits for it: what is not ready is looked at next time.
use crate::{
    clock::{self, SECOND},
    events::Event,
    source::{Image, Turned},
    valorant,
};
use rustysteel_media::gpu::{self, Path, Scaler};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc::{Receiver, Sender, SyncSender},
    Arc,
};
use windows::{
    core::Result,
    Win32::{
        Foundation::{E_FAIL, RECT},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
    },
};

/// The looked at part, scaled to the size it has at 1080p, as B, G, R, X
pub struct Look {
    pub time: i64,
    pub data: Vec<u8>,
    pub width: usize,
    /// Nobody looked for a while, so nothing from before counts.
    pub anew: bool,
    /// `View::soft`
    pub soft: i32,
}

struct Way {
    path: Path,
    from: RECT,
    turned: Turned,
    small: ID3D11Texture2D,
    /// Where the processor can read it
    copy: ID3D11Texture2D,
    width: u32,
    soft: i32,
}

pub struct Eye {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    to: SyncSender<Look>,
    wanted: Arc<AtomicBool>,
    anew: bool,
    way: Option<Way>,
    next: i64,
    /// When the copy that is on its way was taken
    waiting: Option<i64>,
}

/// The part of a game picture with the HUD at the top, from left of the middle to the right edge, its width at 1080p, and the size of the
/// HUD compared with 1080p
fn part(all: RECT) -> (RECT, u32, f32) {
    let (w, h) = ((all.right - all.left) as f32, (all.bottom - all.top) as f32);
    let scale = (w / 1920.0).min(h / 1080.0);
    let left = (w / 2.0 - valorant::LEFT as f32 * scale).max(0.0);
    let r = RECT {
        left: all.left + left.round() as i32,
        bottom: all.top + ((valorant::HEIGHT as f32 * scale).round() as i32).min(all.bottom - all.top),
        ..all
    };
    (r, (((w - left) / scale) as u32) & !1, scale)
}

impl Eye {
    pub fn new(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, to: SyncSender<Look>, wanted: Arc<AtomicBool>) -> Self {
        Self {
            dev: dev.clone(),
            ctx: ctx.clone(),
            to,
            wanted,
            anew: true,
            way: None,
            next: 0,
            waiting: None,
        }
    }

    /// # Safety
    /// Only on the thread that owns the device context.
    pub unsafe fn look(&mut self, scaler: &Scaler, image: &Image) -> Result<()> {
        if !self.wanted.load(Relaxed) {
            (self.anew, self.waiting) = (true, None);
            return Ok(());
        }
        if let (Some(time), Some(way)) = (self.waiting, &self.way) {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            match self
                .ctx
                .Map(&way.copy, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut m))
            {
                Err(e) if e.code() == windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING => return Ok(()),
                r => r?,
            }
            let row = way.width as usize * 4;
            let mut data = Vec::with_capacity(row * valorant::HEIGHT as usize);
            for y in 0..valorant::HEIGHT as usize {
                data.extend_from_slice(std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize), row));
            }
            self.ctx.Unmap(&way.copy, 0);
            self.waiting = None;
            // When the reader is behind, this look is left out.
            let sent = self.to.try_send(Look {
                time,
                data,
                width: way.width as usize,
                anew: self.anew,
                soft: way.soft,
            });
            self.anew &= sent.is_err();
        }
        let now = clock::now();
        if self.waiting.is_some() || now < self.next {
            return Ok(());
        }
        self.next = now + SECOND / valorant::RATE;
        let (from, width, scale) = part(image.part);
        if self
            .way
            .as_ref()
            .is_none_or(|w| w.from != from || w.width != width || w.turned != image.turned)
        {
            let to = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: valorant::HEIGHT as i32,
            };
            self.way = Some(Way {
                path: image.way(scaler, &from, &to, ((width, valorant::HEIGHT), gpu::RGB), valorant::RATE as u32)?,
                from,
                turned: image.turned,
                small: self.texture(width, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?,
                copy: self.texture(width, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?,
                width,
                soft: valorant::soft(scale),
            });
        }
        if let Some(way) = &self.way {
            scaler.run(&way.path, (&image.texture, 0), (&way.small, 0))?;
            self.ctx.CopyResource(&way.copy, &way.small);
            self.waiting = Some(now);
        }
        Ok(())
    }

    unsafe fn texture(&self, width: u32, usage: D3D11_USAGE, bind: u32, access: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: valorant::HEIGHT,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: access,
            MiscFlags: 0,
        };
        let mut t = None;
        self.dev.CreateTexture2D(&d, None, Some(&mut t))?;
        t.ok_or_else(|| E_FAIL.into())
    }
}

/// Reads the looks until the recording ends.
pub fn read(looks: &Receiver<Look>, tell: &Sender<Event>) {
    let mut watch = valorant::Watch::default();
    for l in looks {
        if l.anew {
            watch = valorant::Watch::default();
        }
        let view = valorant::View {
            data: &l.data,
            stride: l.width * 4,
            width: l.width,
            soft: l.soft,
        };
        for e in watch.look(l.time, &view.read()) {
            rustysteel_common::log!("{:?}", e.kind);
            let _ = tell.send(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hud_has_the_same_size_on_every_screen() {
        let of = |w, h| {
            part(RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            })
        };
        let r = |left, right, bottom| RECT { left, top: 0, right, bottom };
        assert_eq!(of(1920, 1080), (r(440, 1920, 330), 1480, 1.0));
        assert_eq!(of(2560, 1440), (r(587, 2560, 440), 1480, 4.0 / 3.0));
        assert_eq!(of(3440, 1440), (r(1027, 3440, 440), 1810, 4.0 / 3.0));
        assert_eq!(of(1440, 1080), (r(330, 1440, 248), 1480, 0.75));
    }
}
