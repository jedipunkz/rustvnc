use vnc::Rect;

/// 前回の `take_patch` 以降に変わった領域の RGBA 画素。
pub struct Patch {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// リモート画面。サーバの値は信用せず、範囲外の矩形はエラーにする。
#[derive(Default)]
pub struct Framebuffer {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    /// 変更領域の外接矩形 (x0, y0, x1, y1)。
    dirty: Option<(usize, usize, usize, usize)>,
}

impl Framebuffer {
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub(crate) fn resize(&mut self, width: u16, height: u16) {
        (self.width, self.height) = (width.into(), height.into());
        self.rgba = [0, 0, 0, 255].repeat(self.width * self.height);
        self.dirty = Some((0, 0, self.width, self.height));
    }

    pub(crate) fn draw(&mut self, rect: Rect, data: &[u8]) -> Result<(), String> {
        let (x, y, w, h) = self.check(rect)?;
        if data.len() != w * h * 4 {
            return Err("画像データの長さが不正".into());
        }
        if w == 0 || h == 0 {
            return Ok(());
        }
        for (row, src) in data.chunks_exact(w * 4).enumerate() {
            let start = ((y + row) * self.width + x) * 4;
            let dst = &mut self.rgba[start..start + w * 4];
            dst.copy_from_slice(src);
            // 4 byte 目は未定義の padding として届くため不透明に固定する。
            dst.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        self.mark(x, y, w, h);
        Ok(())
    }

    pub(crate) fn copy(&mut self, dst: Rect, src: Rect) -> Result<(), String> {
        let (dx, dy, w, h) = self.check(dst)?;
        let (sx, sy, sw, sh) = self.check(src)?;
        if (w, h) != (sw, sh) {
            return Err("コピー元と先の大きさが不一致".into());
        }
        let mut copy_row = |row: usize| {
            let from = ((sy + row) * self.width + sx) * 4;
            let to = ((dy + row) * self.width + dx) * 4;
            self.rgba.copy_within(from..from + w * 4, to);
        };
        // 領域が重なるとき、読む前の行を上書きしない順に処理する。
        if dy > sy {
            (0..h).rev().for_each(&mut copy_row);
        } else {
            (0..h).for_each(&mut copy_row);
        }
        self.mark(dx, dy, w, h);
        Ok(())
    }

    pub fn take_patch(&mut self) -> Option<Patch> {
        let (x0, y0, x1, y1) = self.dirty.take()?;
        let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            let row = y * self.width;
            rgba.extend_from_slice(&self.rgba[(row + x0) * 4..(row + x1) * 4]);
        }
        Some(Patch {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
            rgba,
        })
    }

    fn check(&self, r: Rect) -> Result<(usize, usize, usize, usize), String> {
        let (x, y, w, h) = (r.x.into(), r.y.into(), r.width.into(), r.height.into());
        if x + w > self.width || y + h > self.height {
            return Err("画面外の矩形を受信した".into());
        }
        Ok((x, y, w, h))
    }

    fn mark(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let (x0, y0, x1, y1) = self.dirty.unwrap_or((x, y, x + w, y + h));
        self.dirty = Some((x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn reds(fb: &Framebuffer) -> Vec<u8> {
        fb.rgba.iter().step_by(4).copied().collect()
    }

    #[test]
    fn overlapping_copy_both_directions() {
        let mut fb = Framebuffer::default();
        let pixels: Vec<u8> = (1..=4).flat_map(|r| [r, 0, 0, 0]).collect();

        fb.resize(1, 4);
        fb.draw(rect(0, 0, 1, 4), &pixels).unwrap();
        fb.copy(rect(0, 1, 1, 3), rect(0, 0, 1, 3)).unwrap();
        assert_eq!(reds(&fb), [1, 1, 2, 3]);

        fb.draw(rect(0, 0, 1, 4), &pixels).unwrap();
        fb.copy(rect(0, 0, 1, 3), rect(0, 1, 1, 3)).unwrap();
        assert_eq!(reds(&fb), [2, 3, 4, 4]);
        assert!(fb.rgba.iter().skip(3).step_by(4).all(|a| *a == 255));
    }

    #[test]
    fn rejects_bad_input_and_tracks_dirty() {
        let mut fb = Framebuffer::default();
        fb.resize(4, 4);
        fb.take_patch().unwrap();
        assert!(fb.draw(rect(3, 0, 2, 1), &[0; 8]).is_err());
        assert!(fb.draw(rect(0, 0, 2, 1), &[0; 4]).is_err());
        assert!(fb.copy(rect(0, 0, 1, 1), rect(4, 4, 1, 1)).is_err());
        assert!(fb.take_patch().is_none());

        fb.draw(rect(1, 1, 1, 1), &[9; 4]).unwrap();
        fb.draw(rect(2, 3, 1, 1), &[9; 4]).unwrap();
        let p = fb.take_patch().unwrap();
        assert_eq!(
            (p.x, p.y, p.width, p.height, p.rgba.len()),
            (1, 1, 2, 3, 24)
        );
    }

    #[test]
    fn overlapping_copy_within_a_row() {
        let mut fb = Framebuffer::default();
        let pixels: Vec<u8> = (1..=4).flat_map(|r| [r, 0, 0, 0]).collect();

        fb.resize(4, 1);
        fb.draw(rect(0, 0, 4, 1), &pixels).unwrap();
        fb.copy(rect(1, 0, 3, 1), rect(0, 0, 3, 1)).unwrap();
        assert_eq!(reds(&fb), [1, 1, 2, 3]);

        fb.draw(rect(0, 0, 4, 1), &pixels).unwrap();
        fb.copy(rect(0, 0, 3, 1), rect(1, 0, 3, 1)).unwrap();
        assert_eq!(reds(&fb), [2, 3, 4, 4]);
    }

    #[test]
    fn copy_rejects_size_mismatch_and_marks_only_the_destination() {
        let mut fb = Framebuffer::default();
        fb.resize(4, 4);
        fb.take_patch().unwrap();
        assert!(fb.copy(rect(0, 0, 2, 1), rect(0, 0, 1, 2)).is_err());
        assert!(fb.take_patch().is_none());

        fb.copy(rect(2, 3, 2, 1), rect(0, 0, 2, 1)).unwrap();
        let p = fb.take_patch().unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (2, 3, 2, 1));
    }

    #[test]
    fn patch_holds_the_pixels_of_the_changed_area() {
        let mut fb = Framebuffer::default();
        assert!(fb.take_patch().is_none());
        fb.resize(3, 3);
        fb.take_patch().unwrap();

        fb.draw(rect(1, 1, 2, 1), &[1, 2, 3, 0, 4, 5, 6, 0])
            .unwrap();
        let p = fb.take_patch().unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (1, 1, 2, 1));
        assert_eq!(p.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn empty_rect_changes_nothing() {
        let mut fb = Framebuffer::default();
        fb.resize(2, 2);
        fb.take_patch().unwrap();
        fb.draw(rect(2, 2, 0, 0), &[]).unwrap();
        fb.copy(rect(0, 0, 0, 2), rect(1, 0, 0, 2)).unwrap();
        assert!(fb.take_patch().is_none());
    }

    #[test]
    fn resize_clears_the_screen_and_marks_all_of_it() {
        let mut fb = Framebuffer::default();
        fb.resize(1, 1);
        fb.draw(rect(0, 0, 1, 1), &[9; 4]).unwrap();
        fb.resize(2, 1);
        assert_eq!(fb.size(), (2, 1));
        let p = fb.take_patch().unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (0, 0, 2, 1));
        assert_eq!(p.rgba, [0, 0, 0, 255, 0, 0, 0, 255]);
    }
}
