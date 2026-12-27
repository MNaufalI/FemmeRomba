use std::ffi::c_void;
use std::io::Cursor;
use std::mem::size_of;
use std::ptr;
use std::slice;

use tiny_skia::{
    BlendMode, FilterQuality, IntSize, Pixmap, PixmapMut, PixmapPaint, Transform,
};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::motion::PetMotionController;

/// Dekode aset GIF tertanam sekali saat startup menjadi Premultiplied BGRA
/// agar tiny-skia langsung merender ke DIBSection Win32 tanpa salin/swap per frame.
pub fn decode_sprite_bgra(bytes: &[u8]) -> Result<Pixmap, String> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);

    let mut decoder = opts
        .read_info(Cursor::new(bytes))
        .map_err(|e| format!("Gagal membaca header GIF: {e}"))?;

    let screen_w = decoder.width() as usize;
    let screen_h = decoder.height() as usize;
    if screen_w == 0 || screen_h == 0 {
        return Err("Dimensi sprite GIF tidak valid".to_string());
    }

    let frame = decoder
        .read_next_frame()
        .map_err(|e| format!("Gagal mendekode frame GIF: {e}"))?
        .ok_or_else(|| "GIF tidak memiliki frame".to_string())?;

    let mut bgra_premul = vec![0u8; screen_w * screen_h * 4];
    let frame_w = frame.width as usize;
    let frame_h = frame.height as usize;
    let left = frame.left as usize;
    let top = frame.top as usize;

    for fy in 0..frame_h {
        let dy = top + fy;
        if dy >= screen_h {
            break;
        }
        for fx in 0..frame_w {
            let dx = left + fx;
            if dx >= screen_w {
                break;
            }
            let src_i = (fy * frame_w + fx) * 4;
            let dst_i = (dy * screen_w + dx) * 4;

            let r = frame.buffer[src_i] as u16;
            let g = frame.buffer[src_i + 1] as u16;
            let b = frame.buffer[src_i + 2] as u16;
            let a = frame.buffer[src_i + 3] as u16;

            bgra_premul[dst_i] = ((b * a + 127) / 255) as u8;
            bgra_premul[dst_i + 1] = ((g * a + 127) / 255) as u8;
            bgra_premul[dst_i + 2] = ((r * a + 127) / 255) as u8;
            bgra_premul[dst_i + 3] = a as u8;
        }
    }

    let size = IntSize::from_wh(screen_w as u32, screen_h as u32)
        .ok_or_else(|| "Dimensi sprite tidak valid".to_string())?;
    Pixmap::from_vec(bgra_premul, size).ok_or_else(|| "Gagal membuat Pixmap sprite".to_string())
}

/// Downscale area-averaging untuk buffer Premultiplied BGRA.
/// Bobot selalu non-negatif sehingga invarian premultiplied (c <= a) tetap terjaga tanpa ringing.
fn downscale_area_premul(src: &Pixmap, dst_w: u32, dst_h: u32) -> Option<Pixmap> {
    let src_w = src.width() as usize;
    let src_h = src.height() as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if dw == 0 || dh == 0 || dw > src_w || dh > src_h {
        return None;
    }

    let src_data = src.data();
    let mut dst_data = vec![0u8; dw * dh * 4];
    let scale_x = src_w as f32 / dw as f32;
    let scale_y = src_h as f32 / dh as f32;

    for dy in 0..dh {
        let y0 = dy as f32 * scale_y;
        let y1 = (dy + 1) as f32 * scale_y;
        let sy_start = (y0.floor() as usize).min(src_h - 1);
        let sy_end = (y1.ceil() as usize).min(src_h);

        for dx in 0..dw {
            let x0 = dx as f32 * scale_x;
            let x1 = (dx + 1) as f32 * scale_x;
            let sx_start = (x0.floor() as usize).min(src_w - 1);
            let sx_end = (x1.ceil() as usize).min(src_w);

            let mut acc_b = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_r = 0.0f32;
            let mut acc_a = 0.0f32;
            let mut acc_w = 0.0f32;

            for sy in sy_start..sy_end {
                let wy = y1.min((sy + 1) as f32) - y0.max(sy as f32);
                if wy <= 0.0 {
                    continue;
                }
                let row_off = sy * src_w;
                for sx in sx_start..sx_end {
                    let wx = x1.min((sx + 1) as f32) - x0.max(sx as f32);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = (row_off + sx) * 4;
                    acc_b += src_data[idx] as f32 * w;
                    acc_g += src_data[idx + 1] as f32 * w;
                    acc_r += src_data[idx + 2] as f32 * w;
                    acc_a += src_data[idx + 3] as f32 * w;
                    acc_w += w;
                }
            }

            let out_idx = (dy * dw + dx) * 4;
            if acc_w > 0.0 {
                let inv_w = 1.0 / acc_w;
                let a = (acc_a * inv_w).round().clamp(0.0, 255.0) as u8;
                let b = ((acc_b * inv_w).round().clamp(0.0, 255.0) as u8).min(a);
                let g = ((acc_g * inv_w).round().clamp(0.0, 255.0) as u8).min(a);
                let r = ((acc_r * inv_w).round().clamp(0.0, 255.0) as u8).min(a);
                dst_data[out_idx] = b;
                dst_data[out_idx + 1] = g;
                dst_data[out_idx + 2] = r;
                dst_data[out_idx + 3] = a;
            }
        }
    }

    let size = IntSize::from_wh(dst_w, dst_h)?;
    Pixmap::from_vec(dst_data, size)
}

pub struct LayeredPetRenderer {
    sprite: Pixmap,
    scaled_sprite: Option<Pixmap>,
    cached_pet_size: (i32, i32),
    mem_dc: HDC,
    hbitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u8,
    surface_size: i32,
}

impl LayeredPetRenderer {
    pub fn new(sprite: Pixmap) -> Result<Self, String> {
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err("Gagal membuat Compatible DC".to_string());
        }

        Ok(Self {
            sprite,
            scaled_sprite: None,
            cached_pet_size: (0, 0),
            mem_dc,
            hbitmap: HBITMAP::default(),
            old_bitmap: HGDIOBJ::default(),
            bits: ptr::null_mut(),
            surface_size: 0,
        })
    }

    /// Pre-downscale sprite ke ~1.5x ukuran pet agar bilinear per-frame selalu di rentang 0.65x..1.0x
    /// (menghilangkan aliasing < 0.5x sekaligus meningkatkan cache locality CPU).
    fn ensure_scaled_sprite(&mut self, pet_w: i32, pet_h: i32) {
        if self.cached_pet_size == (pet_w, pet_h) {
            return;
        }
        self.cached_pet_size = (pet_w, pet_h);

        let target_w = ((pet_w.max(1) as f32) * 1.5).ceil() as u32;
        let target_h = ((pet_h.max(1) as f32) * 1.5).ceil() as u32;

        if target_w < self.sprite.width() && target_h < self.sprite.height() {
            self.scaled_sprite = downscale_area_premul(&self.sprite, target_w, target_h);
        } else {
            self.scaled_sprite = None;
        }
    }

    fn ensure_surface(&mut self, size: i32) -> Result<(), String> {
        if self.surface_size == size && !self.hbitmap.is_invalid() && !self.bits.is_null() {
            return Ok(());
        }

        self.release_surface();

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // Top-down DIBSection (cocok langsung dengan tiny-skia)
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut raw_bits: *mut c_void = ptr::null_mut();
        let hbitmap = unsafe {
            CreateDIBSection(
                self.mem_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut raw_bits,
                None,
                0,
            )
        }
        .map_err(|e| format!("CreateDIBSection gagal: {e}"))?;

        if raw_bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(hbitmap.0));
            }
            return Err("Pointer buffer DIBSection kosong".to_string());
        }

        self.old_bitmap = unsafe { SelectObject(self.mem_dc, HGDIOBJ(hbitmap.0)) };
        self.hbitmap = hbitmap;
        self.bits = raw_bits as *mut u8;
        self.surface_size = size;
        Ok(())
    }

    pub fn render(&mut self, hwnd: HWND, motion: &PetMotionController) -> Result<(), String> {
        let size = motion.canvas_size.max(1);
        self.ensure_surface(size)?;
        self.ensure_scaled_sprite(motion.pet_width, motion.pet_height);

        let byte_len = (size as usize) * (size as usize) * 4;
        let pixel_buf = unsafe { slice::from_raw_parts_mut(self.bits, byte_len) };
        pixel_buf.fill(0);

        let mut canvas = PixmapMut::from_bytes(pixel_buf, size as u32, size as u32)
            .ok_or_else(|| "Gagal memetakan buffer DIBSection ke PixmapMut".to_string())?;

        let active_sprite = self.scaled_sprite.as_ref().unwrap_or(&self.sprite);

        let half = size as f32 * 0.5;
        let edge_sink = (motion.pet_height as f32 * 0.03).max(2.0);
        let draw_w = motion.pet_width as f32 * motion.scale_x;
        let draw_h = motion.pet_height as f32 * motion.scale_y;

        let edge_pivot_y = half + edge_sink + motion.submerge_y;
        let dangle_pivot_y = -(motion.pet_height as f32) * 0.30;
        let pivot_y = edge_pivot_y + (dangle_pivot_y - edge_pivot_y) * motion.drag_blend;

        let edge_sprite_y = -draw_h;
        let dangle_sprite_y = -draw_h * 0.20;
        let sprite_y = edge_sprite_y + (dangle_sprite_y - edge_sprite_y) * motion.drag_blend;

        let sx = draw_w / active_sprite.width() as f32;
        let sy = draw_h / active_sprite.height() as f32;

        // Urutan transformasi identik dengan GDI+ Prepend di Program_2.cs
        let transform = Transform::from_translate(half, half)
            .pre_rotate(motion.angle)
            .pre_translate(0.0, pivot_y)
            .pre_rotate(motion.tilt_angle)
            .pre_translate(-draw_w * 0.5, sprite_y)
            .pre_scale(sx, sy);

        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: BlendMode::SourceOver,
            quality: FilterQuality::Bilinear,
        };

        canvas.draw_pixmap(0, 0, active_sprite.as_ref(), &paint, transform, None);

        let top_pos = POINT {
            x: motion.x.round() as i32,
            y: motion.y.round() as i32,
        };
        let size_struct = SIZE { cx: size, cy: size };
        let point_source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&top_pos),
                Some(&size_struct),
                self.mem_dc,
                Some(&point_source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }

        Ok(())
    }

    fn release_surface(&mut self) {
        if !self.mem_dc.is_invalid() && !self.old_bitmap.is_invalid() {
            unsafe {
                SelectObject(self.mem_dc, self.old_bitmap);
            }
            self.old_bitmap = HGDIOBJ::default();
        }
        if !self.hbitmap.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.hbitmap.0));
            }
            self.hbitmap = HBITMAP::default();
        }
        self.bits = ptr::null_mut();
        self.surface_size = 0;
    }
}

impl Drop for LayeredPetRenderer {
    fn drop(&mut self) {
        self.release_surface();
        if !self.mem_dc.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.mem_dc);
            }
            self.mem_dc = HDC::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_and_downscale_preserve_premul_invariant() {
        let bytes = include_bytes!("../assets/femme.gif");
        let sprite = decode_sprite_bgra(bytes).expect("decode femme.gif gagal");
        assert_eq!((sprite.width(), sprite.height()), (379, 235));

        let scaled = downscale_area_premul(&sprite, 219, 137).expect("downscale gagal");
        assert_eq!((scaled.width(), scaled.height()), (219, 137));

        for &[b, g, r, a] in scaled.data().as_chunks::<4>().0 {
            assert!(b <= a && g <= a && r <= a);
        }
    }
}