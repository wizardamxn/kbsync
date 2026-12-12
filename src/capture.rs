//! Screen capture via DXGI Desktop Duplication. The frame never leaves the GPU at full size:
//! it is copied into a mip-mapped texture, GenerateMips box-filters it down, and only one
//! small mip level (~60x33) is read back to the CPU and averaged into the key grid.

use windows::{
    core::{Interface, Result},
    Win32::{
        Foundation::{E_FAIL, HMODULE},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
};

pub const COLS: usize = 16;
pub const ROWS: usize = 6;

struct Mip {
    w: u32,
    h: u32,
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    staging: ID3D11Texture2D,
    level: u32,
    mw: usize,
    mh: usize,
}

pub struct Capture {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
    dup: IDXGIOutputDuplication,
    mip: Option<Mip>,
}

impl Capture {
    /// `monitor` counts outputs across all adapters, in DXGI order (0 is normally the primary).
    pub fn new(monitor: usize) -> Result<Capture> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut idx = 0;
            let mut a = 0;
            while let Ok(adapter) = factory.EnumAdapters1(a) {
                let mut o = 0;
                while let Ok(out) = adapter.EnumOutputs(o) {
                    if idx == monitor {
                        let mut dev = None;
                        let mut ctx = None;
                        D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            HMODULE::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            None,
                            D3D11_SDK_VERSION,
                            Some(&mut dev),
                            None,
                            Some(&mut ctx),
                        )?;
                        let dev = dev.unwrap();
                        let output: IDXGIOutput1 = out.cast()?;
                        let dup = output.DuplicateOutput(&dev)?;
                        return Ok(Capture { dev, ctx: ctx.unwrap(), output, dup, mip: None });
                    }
                    idx += 1;
                    o += 1;
                }
                a += 1;
            }
            Err(E_FAIL.into())
        }
    }

    /// Re-open duplication after ACCESS_LOST (mode change, UAC prompt, fullscreen switch).
    pub fn reset(&mut self) -> Result<()> {
        unsafe {
            self.dup = self.output.DuplicateOutput(&self.dev)?;
        }
        Ok(())
    }

    /// Grabs the newest frame if the screen changed. Fills `grid[col * ROWS + row]` with RGB
    /// averages and returns true; returns false when nothing new was drawn.
    pub fn grab(&mut self, grid: &mut [[f32; 3]; COLS * ROWS]) -> Result<bool> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match self.dup.AcquireNextFrame(0, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) => return Err(e),
            }
            let r = if info.LastPresentTime == 0 { Ok(false) } else { self.process(res.unwrap(), grid) };
            let _ = self.dup.ReleaseFrame();
            r
        }
    }

    unsafe fn process(&mut self, res: IDXGIResource, grid: &mut [[f32; 3]; COLS * ROWS]) -> Result<bool> {
        let tex: ID3D11Texture2D = res.cast()?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        if d.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(E_FAIL.into());
        }
        if self.mip.as_ref().map_or(true, |m| m.w != d.Width || m.h != d.Height) {
            self.mip = Some(self.make_mip(&d)?);
        }
        let m = self.mip.as_ref().unwrap();
        self.ctx.CopySubresourceRegion(&m.tex, 0, 0, 0, 0, &tex, 0, None);
        self.ctx.GenerateMips(&m.srv);
        self.ctx.CopySubresourceRegion(&m.staging, 0, 0, 0, 0, &m.tex, m.level, None);

        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(&m.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let base = map.pData as *const u8;
        let pitch = map.RowPitch as usize;
        let (mw, mh) = (m.mw, m.mh);
        for c in 0..COLS {
            let x0 = c * mw / COLS;
            let x1 = ((c + 1) * mw / COLS).max(x0 + 1);
            for r in 0..ROWS {
                let y0 = r * mh / ROWS;
                let y1 = ((r + 1) * mh / ROWS).max(y0 + 1);
                let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
                for y in y0..y1 {
                    let row = base.add(y * pitch);
                    for x in x0..x1 {
                        let px = row.add(x * 4);
                        sb += *px as u32;
                        sg += *px.add(1) as u32;
                        sr += *px.add(2) as u32;
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as f32;
                grid[c * ROWS + r] = [sr as f32 / n, sg as f32 / n, sb as f32 / n];
            }
        }
        self.ctx.Unmap(&m.staging, 0);
        Ok(true)
    }

    unsafe fn make_mip(&self, d: &D3D11_TEXTURE2D_DESC) -> Result<Mip> {
        // smallest mip that still has a few pixels per key cell
        let mut level = 0;
        while (d.Width >> (level + 1)) >= (COLS as u32 * 3) && (d.Height >> (level + 1)) >= (ROWS as u32 * 3) {
            level += 1;
        }
        let mw = (d.Width >> level).max(1);
        let mh = (d.Height >> level).max(1);

        let md = D3D11_TEXTURE2D_DESC {
            Width: d.Width,
            Height: d.Height,
            MipLevels: level + 1,
            ArraySize: 1,
            Format: d.Format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let mut tex = None;
        self.dev.CreateTexture2D(&md, None, Some(&mut tex))?;
        let tex = tex.unwrap();
        let mut srv = None;
        self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv))?;

        let sd = D3D11_TEXTURE2D_DESC {
            Width: mw,
            Height: mh,
            MipLevels: 1,
            ArraySize: 1,
            Format: d.Format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        self.dev.CreateTexture2D(&sd, None, Some(&mut staging))?;

        Ok(Mip {
            w: d.Width,
            h: d.Height,
            tex,
            srv: srv.unwrap(),
            staging: staging.unwrap(),
            level,
            mw: mw as usize,
            mh: mh as usize,
        })
    }
}
