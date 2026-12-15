//! Framebuffer model — RGBA8888 pixels + dirty-region tracking, shared between the
//! platform backend (which fills it from easyos) and the RFB server (which sends
//! dirty rectangles to clients). Deliberately simple: one ARGB buffer, full-frame
//! or per-tile dirty bits so a static desktop costs almost no bandwidth.

#[derive(Clone)]
pub struct Framebuffer {
    pub width: u16,
    pub height: u16,
    /// Pixels as 0xAARRGGBB. The top byte is the source's X/alpha byte and is
    /// preserved so a real ARGB frame round-trips byte-for-byte over the wire.
    pub px: Vec<u32>,
    /// One dirty flag per 32x32 tile; the RFB server sends only dirty tiles.
    dirty: Vec<bool>,
    tile_w: u16,
    tile_h: u16,
    tiles_x: u16,
    tiles_y: u16,
}

impl Framebuffer {
    pub fn new(width: u16, height: u16) -> Framebuffer {
        let tile = 32u16;
        let tiles_x = ((width + tile - 1) / tile).max(1);
        let tiles_y = ((height + tile - 1) / tile).max(1);
        Framebuffer {
            width,
            height,
            px: vec![0u32; width as usize * height as usize],
            dirty: vec![true; tiles_x as usize * tiles_y as usize],
            tile_w: tile,
            tile_h: tile,
            tiles_x,
            tiles_y,
        }
    }

    /// Copy a whole RGBA frame (0x00RRGGBB) in and mark everything dirty.
    pub fn blit_rgba(&mut self, src: &[u32]) {
        let n = self.px.len().min(src.len());
        self.px[..n].copy_from_slice(&src[..n]);
        self.mark_all_dirty();
    }

    /// Fill the buffer with a solid color (used by backends that paint a test frame).
    pub fn fill(&mut self, color: u32) {
        for p in self.px.iter_mut() { *p = color; }
        self.mark_all_dirty();
    }

    pub fn set_px(&mut self, x: u16, y: u16, color: u32) {
        if x < self.width && y < self.height {
            self.px[y as usize * self.width as usize + x as usize] = color;
            self.mark_dirty(x, y);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        for d in self.dirty.iter_mut() { *d = true; }
    }

    pub fn mark_dirty(&mut self, x: u16, y: u16) {
        let tx = (x / self.tile_w).min(self.tiles_x - 1);
        let ty = (y / self.tile_h).min(self.tiles_y - 1);
        self.dirty[ty as usize * self.tiles_x as usize + tx as usize] = true;
    }

    /// Return the rectangles that are dirty and clear their flags. Each rect is
    /// (x, y, w, h) in pixels, clamped to the framebuffer.
    pub fn take_dirty_rects(&mut self) -> Vec<(u16, u16, u16, u16)> {
        let mut out = Vec::new();
        for ty in 0..self.tiles_y {
            for tx in 0..self.tiles_x {
                let idx = ty as usize * self.tiles_x as usize + tx as usize;
                if !self.dirty[idx] { continue; }
                self.dirty[idx] = false;
                let x = tx * self.tile_w;
                let y = ty * self.tile_h;
                let w = self.tile_w.min(self.width.saturating_sub(x));
                let h = self.tile_h.min(self.height.saturating_sub(y));
                if w > 0 && h > 0 { out.push((x, y, w, h)); }
            }
        }
        out
    }

    /// Extract one rect into a packed RGBA byte buffer (little-endian 0x00RRGGBB),
    /// row-major, for a raw RFB update.
    pub fn rect_bytes(&self, x: u16, y: u16, w: u16, h: u16) -> Vec<u8> {
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for row in 0..h {
            for col in 0..w {
                let p = self.px[(y + row) as usize * self.width as usize + (x + col) as usize];
                // RFB raw pixels, little-endian: B, G, R, X. X is carried through from
                // the source's top byte (a real compositor frame has 0xFF there), so the
                // relay is byte-exact; synthetic fills with 0x00RRGGBB emit X=0.
                out.push((p & 0xff) as u8);          // B
                out.push(((p >> 8) & 0xff) as u8);   // G
                out.push(((p >> 16) & 0xff) as u8);  // R
                out.push(((p >> 24) & 0xff) as u8);  // X / alpha
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_tiles_then_clear() {
        let mut fb = Framebuffer::new(64, 64);
        let rects = fb.take_dirty_rects();
        assert_eq!(rects.len(), 4); // 2x2 tiles of 32px
        assert!(fb.take_dirty_rects().is_empty()); // cleared
        fb.set_px(40, 40, 0xff0000);
        let r = fb.take_dirty_rects();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], (32, 32, 32, 32));
    }

    #[test]
    fn rect_bytes_bgrx_order() {
        let mut fb = Framebuffer::new(2, 1);
        fb.px[0] = 0x00112233; // R=0x11 G=0x22 B=0x33
        let b = fb.rect_bytes(0, 0, 1, 1);
        assert_eq!(b, vec![0x33, 0x22, 0x11, 0x00]);
    }
}
