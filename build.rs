use std::env;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

const ICON_SIZES: &[u32] = &[16, 24, 32, 48, 64];
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const APP_ICON_GROUP_ID: u16 = 1;

fn main() {
    println!("cargo:rerun-if-changed=assets/femme.gif");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let gif_bytes = fs::read("assets/femme.gif").expect("Gagal membaca assets/femme.gif");
    let (src_w, src_h, src_rgba) = decode_first_frame_rgba(&gif_bytes);
    let (crop_w, crop_h, crop_rgba) = crop_opaque_bbox(src_w, src_h, &src_rgba);

    let mut icons: Vec<(u16, u32, Vec<u8>)> = Vec::with_capacity(ICON_SIZES.len());
    for (idx, &size) in ICON_SIZES.iter().enumerate() {
        let square = fit_square_area_rgba(crop_w, crop_h, &crop_rgba, size);
        let dib = encode_icon_dib(size, &square);
        icons.push(((idx + 1) as u16, size, dib));
    }

    let group_data = encode_group_icon(&icons);

    let mut res = Vec::new();
    // Header kosong 32-byte standar format Win32 .res
    res.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, // DataSize = 0
        0x20, 0x00, 0x00, 0x00, // HeaderSize = 32
        0xFF, 0xFF, 0x00, 0x00, // Type = 0
        0xFF, 0xFF, 0x00, 0x00, // Name = 0
        0x00, 0x00, 0x00, 0x00, // DataVersion
        0x00, 0x00, // MemoryFlags
        0x00, 0x00, // LanguageId
        0x00, 0x00, 0x00, 0x00, // Version
        0x00, 0x00, 0x00, 0x00, // Characteristics
    ]);

    for (id, _size, dib) in &icons {
        append_res_entry(&mut res, RT_ICON, *id, dib);
    }
    append_res_entry(&mut res, RT_GROUP_ICON, APP_ICON_GROUP_ID, &group_data);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR tidak ditemukan"));
    let res_path = out_dir.join("femme_icon.res");
    fs::write(&res_path, &res).expect("Gagal menulis file resource icon");

    // MSVC link.exe mendukung file .res secara langsung untuk executable binary
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

fn decode_first_frame_rgba(bytes: &[u8]) -> (usize, usize, Vec<u8>) {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);

    let mut decoder = opts
        .read_info(Cursor::new(bytes))
        .expect("Gagal membaca header GIF");
    let screen_w = decoder.width() as usize;
    let screen_h = decoder.height() as usize;
    let frame = decoder
        .read_next_frame()
        .expect("Gagal mendekode frame GIF")
        .expect("GIF tidak memiliki frame");

    let mut rgba = vec![0u8; screen_w * screen_h * 4];
    let fw = frame.width as usize;
    let fh = frame.height as usize;
    let left = frame.left as usize;
    let top = frame.top as usize;

    for fy in 0..fh {
        let dy = top + fy;
        if dy >= screen_h {
            break;
        }
        for fx in 0..fw {
            let dx = left + fx;
            if dx >= screen_w {
                break;
            }
            let si = (fy * fw + fx) * 4;
            let di = (dy * screen_w + dx) * 4;
            rgba[di..di + 4].copy_from_slice(&frame.buffer[si..si + 4]);
        }
    }

    (screen_w, screen_h, rgba)
}

fn crop_opaque_bbox(w: usize, h: usize, rgba: &[u8]) -> (usize, usize, Vec<u8>) {
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;

    for y in 0..h {
        for x in 0..w {
            if rgba[(y * w + x) * 4 + 3] > 10 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if min_x > max_x || min_y > max_y {
        return (w, h, rgba.to_vec());
    }

    let cw = max_x - min_x + 1;
    let ch = max_y - min_y + 1;
    let mut out = vec![0u8; cw * ch * 4];
    for y in 0..ch {
        let src_row = ((min_y + y) * w + min_x) * 4;
        let dst_row = y * cw * 4;
        out[dst_row..dst_row + cw * 4].copy_from_slice(&rgba[src_row..src_row + cw * 4]);
    }
    (cw, ch, out)
}

/// Downscale area-averaging berbasis premultiplied alpha lalu konversi kembali ke straight RGBA
/// dan pusatkan ke kanvas persegi `size x size` agar proporsi sprite tidak gepeng.
fn fit_square_area_rgba(src_w: usize, src_h: usize, src_rgba: &[u8], size: u32) -> Vec<u8> {
    let s = size as usize;
    let scale = (s as f32 / src_w as f32).min(s as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).round() as usize).clamp(1, s);
    let dst_h = ((src_h as f32 * scale).round() as usize).clamp(1, s);
    let off_x = (s - dst_w) / 2;
    let off_y = (s - dst_h) / 2;

    let sx_ratio = src_w as f32 / dst_w as f32;
    let sy_ratio = src_h as f32 / dst_h as f32;

    let mut out = vec![0u8; s * s * 4];

    for dy in 0..dst_h {
        let y0 = dy as f32 * sy_ratio;
        let y1 = (dy + 1) as f32 * sy_ratio;
        let sy_start = (y0.floor() as usize).min(src_h - 1);
        let sy_end = (y1.ceil() as usize).min(src_h);

        for dx in 0..dst_w {
            let x0 = dx as f32 * sx_ratio;
            let x1 = (dx + 1) as f32 * sx_ratio;
            let sx_start = (x0.floor() as usize).min(src_w - 1);
            let sx_end = (x1.ceil() as usize).min(src_w);

            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;
            let mut acc_w = 0.0f32;

            for sy in sy_start..sy_end {
                let wy = y1.min((sy + 1) as f32) - y0.max(sy as f32);
                if wy <= 0.0 {
                    continue;
                }
                for sx in sx_start..sx_end {
                    let wx = x1.min((sx + 1) as f32) - x0.max(sx as f32);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = (sy * src_w + sx) * 4;
                    let a = src_rgba[idx + 3] as f32 / 255.0;
                    acc_r += (src_rgba[idx] as f32 * a) * w;
                    acc_g += (src_rgba[idx + 1] as f32 * a) * w;
                    acc_b += (src_rgba[idx + 2] as f32 * a) * w;
                    acc_a += a * w;
                    acc_w += w;
                }
            }

            if acc_w > 0.0 && acc_a > 0.0 {
                let alpha = (acc_a / acc_w).clamp(0.0, 1.0);
                let r = (acc_r / acc_a).round().clamp(0.0, 255.0) as u8;
                let g = (acc_g / acc_a).round().clamp(0.0, 255.0) as u8;
                let b = (acc_b / acc_a).round().clamp(0.0, 255.0) as u8;
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;

                let di = ((off_y + dy) * s + (off_x + dx)) * 4;
                if a > 0 {
                    out[di] = r;
                    out[di + 1] = g;
                    out[di + 2] = b;
                    out[di + 3] = a;
                }
            }
        }
    }

    out
}

/// Format RT_ICON: BITMAPINFOHEADER (40B) + XOR bottom-up straight BGRA + AND 1-bpp mask.
fn encode_icon_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let s = size as usize;
    let xor_len = s * s * 4;
    let and_stride = s.div_ceil(32) * 4;
    let and_len = and_stride * s;

    let mut buf = Vec::with_capacity(40 + xor_len + and_len);

    // BITMAPINFOHEADER
    buf.extend_from_slice(&40u32.to_le_bytes()); // biSize
    buf.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    buf.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    buf.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    buf.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    buf.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    buf.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes()); // biSizeImage
    buf.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    buf.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // XOR color bitmap (bottom-up straight BGRA)
    for y in (0..s).rev() {
        for x in 0..s {
            let idx = (y * s + x) * 4;
            let a = rgba[idx + 3];
            if a == 0 {
                buf.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                buf.extend_from_slice(&[rgba[idx + 2], rgba[idx + 1], rgba[idx], a]);
            }
        }
    }

    // AND transparency mask (bottom-up, 1 = transparan, 0 = terlihat)
    for y in (0..s).rev() {
        let mut row = vec![0u8; and_stride];
        for x in 0..s {
            let a = rgba[(y * s + x) * 4 + 3];
            if a == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        buf.extend_from_slice(&row);
    }

    buf
}

fn encode_group_icon(icons: &[(u16, u32, Vec<u8>)]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(6 + icons.len() * 14);
    buf.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    buf.extend_from_slice(&1u16.to_le_bytes()); // idType = Icon
    buf.extend_from_slice(&(icons.len() as u16).to_le_bytes()); // idCount

    for (id, size, dib) in icons {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        buf.push(dim); // bWidth
        buf.push(dim); // bHeight
        buf.push(0); // bColorCount
        buf.push(0); // bReserved
        buf.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        buf.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        buf.extend_from_slice(&(dib.len() as u32).to_le_bytes()); // dwBytesInRes
        buf.extend_from_slice(&id.to_le_bytes()); // nId
    }

    buf
}

fn append_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
