//! Minimal analytical SVG path rasterizer for the editor's Phosphor icons (replaces `resvg`/`usvg`/`tiny-skia`).
//!
//! Parses `<svg viewBox="..."><path d="..." [opacity="..."]/>...</svg>`, flattens all SVG 1.1 path commands
//! (`M/L/H/V/C/S/Q/T/A/Z`) into line segments, computes exact analytical scanline area coverage (non-zero winding),
//! and composites multiple `<path>` layers with source-over alpha.

use std::f32::consts::PI;

/// Rasterizes an SVG icon into `px * px` alpha coverage bytes (`0..=255`).
pub fn rasterize_alpha(svg: &[u8], px: u32) -> Option<Vec<u8>> {
    if px == 0 {
        return None;
    }
    let text = std::str::from_utf8(svg).ok()?;
    let (vb_x, vb_y, vb_w, vb_h) = parse_viewbox(text).unwrap_or((0.0, 0.0, 256.0, 256.0));
    let span = vb_w.max(vb_h);
    if !(span > 0.0 && span.is_finite()) {
        return None;
    }
    let scale = px as f32 / span;
    let size = px as usize;
    let mut dst_alpha = vec![0.0f32; size * size];
    let mut diffs = vec![0.0f32; size * (size + 1)];
    let mut found_path = false;

    let mut rest = text;
    while let Some(idx) = rest.find("<path") {
        rest = &rest[idx + 5..];
        let Some(end) = rest.find('>') else { break };
        let attrs = &rest[..end];
        rest = &rest[end + 1..];

        let Some(d) = extract_attr(attrs, "d") else { continue };
        let opacity =
            extract_attr(attrs, "opacity").and_then(|s| s.trim().parse::<f32>().ok()).unwrap_or(1.0).clamp(0.0, 1.0);
        if opacity <= 0.0 {
            continue;
        }
        found_path = true;

        diffs.fill(0.0);
        let mut rast = Rasterizer { w: size, h: size, diffs: &mut diffs };
        let mut parser = PathParser::new(d, vb_x, vb_y, scale);
        parser.parse_into(&mut rast);

        for row in 0..size {
            let mut acc = 0.0f32;
            let row_diffs = &diffs[row * (size + 1)..(row + 1) * (size + 1)];
            let row_dst = &mut dst_alpha[row * size..(row + 1) * size];
            for x in 0..size {
                acc += row_diffs[x];
                let cov = acc.abs().min(1.0);
                if cov > 0.0 {
                    let src = cov * opacity;
                    row_dst[x] = src + row_dst[x] * (1.0 - src);
                }
            }
        }
    }

    if !found_path {
        return None;
    }
    Some(dst_alpha.into_iter().map(|a| (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect())
}

fn parse_viewbox(svg: &str) -> Option<(f32, f32, f32, f32)> {
    let start = svg.find("<svg")?;
    let end = svg[start..].find('>')? + start;
    let vb = extract_attr(&svg[start..end], "viewBox")?;
    let mut nums = vb.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|s| !s.is_empty());
    let x = nums.next()?.parse().ok()?;
    let y = nums.next()?.parse().ok()?;
    let w = nums.next()?.parse().ok()?;
    let h = nums.next()?.parse().ok()?;
    Some((x, y, w, h))
}

fn extract_attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let bytes = attrs.as_bytes();
    let nb = name.as_bytes();
    let mut i = 0;
    while i + nb.len() + 2 < bytes.len() {
        if let Some(rel) = attrs[i..].find(name) {
            let pos = i + rel;
            let before_ok = pos == 0 || bytes[pos - 1].is_ascii_whitespace();
            let mut j = pos + nb.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if before_ok && j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let val_start = j + 1;
                    if let Some(q_rel) = bytes[val_start..].iter().position(|&b| b == quote) {
                        return Some(&attrs[val_start..val_start + q_rel]);
                    }
                }
            }
            i = pos + nb.len();
        } else {
            break;
        }
    }
    None
}

// ------------------------------------------------------------------ Analytical scanline rasterizer

struct Rasterizer<'a> {
    w: usize,
    h: usize,
    diffs: &'a mut [f32],
}

impl Rasterizer<'_> {
    fn edge(&mut self, mut x0: f32, mut y0: f32, mut x1: f32, mut y1: f32) {
        if (y1 - y0).abs() < 1e-7 {
            return;
        }
        let dir = if y1 > y0 {
            1.0
        } else {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
            -1.0
        };
        let hf = self.h as f32;
        if y1 <= 0.0 || y0 >= hf {
            return;
        }
        let dx = x1 - x0;
        let inv_dy = 1.0 / (y1 - y0);
        let row_start = y0.max(0.0).floor() as usize;
        let row_end = (y1.min(hf).ceil() as usize).min(self.h);
        let stride = self.w + 1;

        for row in row_start..row_end {
            let sy0 = y0.max(row as f32);
            let sy1 = y1.min((row + 1) as f32);
            let dy = sy1 - sy0;
            if dy <= 1e-7 {
                continue;
            }
            let sx0 = x0 + (sy0 - y0) * dx * inv_dy;
            let sx1 = x0 + (sy1 - y0) * dx * inv_dy;
            let (xmin, xmax) = if sx0 <= sx1 { (sx0, sx1) } else { (sx1, sx0) };
            let c0 = xmin.floor() as i32;
            let c1 = xmax.floor() as i32;
            let row_off = row * stride;

            if c0 == c1 || (xmax - xmin) < 1e-6 {
                let mid = 0.5 * (sx0 + sx1);
                let col = mid.floor() as i32;
                let area = dir * dy;
                if col < 0 {
                    self.diffs[row_off] += area;
                } else if (col as usize) < self.w {
                    let frac = (mid - col as f32).clamp(0.0, 1.0);
                    let u = col as usize;
                    self.diffs[row_off + u] += area * (1.0 - frac);
                    self.diffs[row_off + u + 1] += area * frac;
                }
            } else {
                let inv_span = 1.0 / (xmax - xmin);
                let col_end = c1.min(self.w as i32 - 1);
                if c0 < 0 {
                    let cx1 = xmax.min(0.0);
                    if cx1 > xmin {
                        self.diffs[row_off] += dir * dy * (cx1 - xmin) * inv_span;
                    }
                }
                let start = c0.max(0);
                for col in start..=col_end {
                    let cf = col as f32;
                    let cx0 = xmin.max(cf);
                    let cx1 = xmax.min(cf + 1.0);
                    let span = cx1 - cx0;
                    if span <= 0.0 {
                        continue;
                    }
                    let seg_area = dir * dy * span * inv_span;
                    let frac = (0.5 * (cx0 + cx1) - cf).clamp(0.0, 1.0);
                    let u = col as usize;
                    self.diffs[row_off + u] += seg_area * (1.0 - frac);
                    self.diffs[row_off + u + 1] += seg_area * frac;
                }
            }
        }
    }

    fn quad(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), depth: u8) {
        // Distance from control point to chord midpoint.
        let mx = 0.5 * (p0.0 + p2.0) - p1.0;
        let my = 0.5 * (p0.1 + p2.1) - p1.1;
        if depth >= 8 || mx * mx + my * my <= 0.01 {
            self.edge(p0.0, p0.1, p2.0, p2.1);
            return;
        }
        let q0 = (0.5 * (p0.0 + p1.0), 0.5 * (p0.1 + p1.1));
        let q1 = (0.5 * (p1.0 + p2.0), 0.5 * (p1.1 + p2.1));
        let mid = (0.5 * (q0.0 + q1.0), 0.5 * (q0.1 + q1.1));
        self.quad(p0, q0, mid, depth + 1);
        self.quad(mid, q1, p2, depth + 1);
    }

    fn cubic(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), p3: (f32, f32), depth: u8) {
        // Wang / Hain flatness metric against chord (p0 -> p3).
        let d1x = 3.0 * p1.0 - 2.0 * p0.0 - p3.0;
        let d1y = 3.0 * p1.1 - 2.0 * p0.1 - p3.1;
        let d2x = 3.0 * p2.0 - p0.0 - 2.0 * p3.0;
        let d2y = 3.0 * p2.1 - p0.1 - 2.0 * p3.1;
        let err = (d1x * d1x).max(d2x * d2x) + (d1y * d1y).max(d2y * d2y);
        if depth >= 8 || err <= 0.08 {
            self.edge(p0.0, p0.1, p3.0, p3.1);
            return;
        }
        let mid = |a: (f32, f32), b: (f32, f32)| (0.5 * (a.0 + b.0), 0.5 * (a.1 + b.1));
        let p01 = mid(p0, p1);
        let p12 = mid(p1, p2);
        let p23 = mid(p2, p3);
        let p012 = mid(p01, p12);
        let p123 = mid(p12, p23);
        let m = mid(p012, p123);
        self.cubic(p0, p01, p012, m, depth + 1);
        self.cubic(m, p123, p23, p3, depth + 1);
    }
}

// ------------------------------------------------------------------ SVG path parser

struct PathParser<'a> {
    b: &'a [u8],
    i: usize,
    vb_x: f32,
    vb_y: f32,
    scale: f32,
}

impl<'a> PathParser<'a> {
    fn new(d: &'a str, vb_x: f32, vb_y: f32, scale: f32) -> Self {
        Self { b: d.as_bytes(), i: 0, vb_x, vb_y, scale }
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && (self.b[self.i].is_ascii_whitespace() || self.b[self.i] == b',') {
            self.i += 1;
        }
    }

    fn has_number(&mut self) -> bool {
        self.skip_ws();
        self.i < self.b.len() && matches!(self.b[self.i], b'0'..=b'9' | b'+' | b'-' | b'.')
    }

    fn read_num(&mut self) -> Option<f32> {
        self.skip_ws();
        let start = self.i;
        if self.i < self.b.len() && matches!(self.b[self.i], b'+' | b'-') {
            self.i += 1;
        }
        let mut digits = false;
        while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
            self.i += 1;
            digits = true;
        }
        if self.i < self.b.len() && self.b[self.i] == b'.' {
            self.i += 1;
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                self.i += 1;
                digits = true;
            }
        }
        if !digits {
            self.i = start;
            return None;
        }
        if self.i < self.b.len() && matches!(self.b[self.i], b'e' | b'E') {
            let exp_start = self.i;
            self.i += 1;
            if self.i < self.b.len() && matches!(self.b[self.i], b'+' | b'-') {
                self.i += 1;
            }
            let mut exp_digits = false;
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                self.i += 1;
                exp_digits = true;
            }
            if !exp_digits {
                self.i = exp_start;
            }
        }
        std::str::from_utf8(&self.b[start..self.i]).ok()?.parse::<f32>().ok()
    }

    fn read_flag(&mut self) -> Option<bool> {
        self.skip_ws();
        if self.i >= self.b.len() {
            return None;
        }
        match self.b[self.i] {
            b'0' => {
                self.i += 1;
                Some(false)
            }
            b'1' => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }

    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.vb_x) * self.scale, (y - self.vb_y) * self.scale)
    }

    fn parse_into(&mut self, r: &mut Rasterizer<'_>) {
        let mut cmd = 0u8;
        let (mut cx, mut cy) = (0.0f32, 0.0f32);
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let mut last_cubic: Option<(f32, f32)> = None;
        let mut last_quad: Option<(f32, f32)> = None;
        let mut open = false;

        loop {
            self.skip_ws();
            if self.i >= self.b.len() {
                break;
            }
            if self.b[self.i].is_ascii_alphabetic() {
                cmd = self.b[self.i];
                self.i += 1;
            } else if cmd == 0 {
                break;
            }

            match cmd {
                b'M' | b'm' => {
                    let rel = cmd == b'm';
                    let (Some(x), Some(y)) = (self.read_num(), self.read_num()) else { break };
                    if open {
                        let a = self.map(cx, cy);
                        let b = self.map(sx, sy);
                        r.edge(a.0, a.1, b.0, b.1);
                    }
                    cx = if rel { cx + x } else { x };
                    cy = if rel { cy + y } else { y };
                    sx = cx;
                    sy = cy;
                    open = true;
                    last_cubic = None;
                    last_quad = None;
                    // Subsequent coordinate pairs after M/m are implicit L/l.
                    cmd = if rel { b'l' } else { b'L' };
                }
                b'L' | b'l' => {
                    let rel = cmd == b'l';
                    let (Some(x), Some(y)) = (self.read_num(), self.read_num()) else { break };
                    let nx = if rel { cx + x } else { x };
                    let ny = if rel { cy + y } else { y };
                    let a = self.map(cx, cy);
                    let b = self.map(nx, ny);
                    r.edge(a.0, a.1, b.0, b.1);
                    cx = nx;
                    cy = ny;
                    last_cubic = None;
                    last_quad = None;
                }
                b'H' | b'h' => {
                    let rel = cmd == b'h';
                    let Some(x) = self.read_num() else { break };
                    let nx = if rel { cx + x } else { x };
                    let a = self.map(cx, cy);
                    let b = self.map(nx, cy);
                    r.edge(a.0, a.1, b.0, b.1);
                    cx = nx;
                    last_cubic = None;
                    last_quad = None;
                }
                b'V' | b'v' => {
                    let rel = cmd == b'v';
                    let Some(y) = self.read_num() else { break };
                    let ny = if rel { cy + y } else { y };
                    let a = self.map(cx, cy);
                    let b = self.map(cx, ny);
                    r.edge(a.0, a.1, b.0, b.1);
                    cy = ny;
                    last_cubic = None;
                    last_quad = None;
                }
                b'C' | b'c' => {
                    let rel = cmd == b'c';
                    let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                        self.read_num(),
                        self.read_num(),
                        self.read_num(),
                        self.read_num(),
                        self.read_num(),
                        self.read_num(),
                    ) else {
                        break;
                    };
                    let (c1x, c1y) = if rel { (cx + x1, cy + y1) } else { (x1, y1) };
                    let (c2x, c2y) = if rel { (cx + x2, cy + y2) } else { (x2, y2) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    r.cubic(self.map(cx, cy), self.map(c1x, c1y), self.map(c2x, c2y), self.map(nx, ny), 0);
                    last_cubic = Some((c2x, c2y));
                    last_quad = None;
                    cx = nx;
                    cy = ny;
                }
                b'S' | b's' => {
                    let rel = cmd == b's';
                    let (Some(x2), Some(y2), Some(x), Some(y)) =
                        (self.read_num(), self.read_num(), self.read_num(), self.read_num())
                    else {
                        break;
                    };
                    let (c1x, c1y) = last_cubic.map_or((cx, cy), |(px, py)| (2.0 * cx - px, 2.0 * cy - py));
                    let (c2x, c2y) = if rel { (cx + x2, cy + y2) } else { (x2, y2) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    r.cubic(self.map(cx, cy), self.map(c1x, c1y), self.map(c2x, c2y), self.map(nx, ny), 0);
                    last_cubic = Some((c2x, c2y));
                    last_quad = None;
                    cx = nx;
                    cy = ny;
                }
                b'Q' | b'q' => {
                    let rel = cmd == b'q';
                    let (Some(x1), Some(y1), Some(x), Some(y)) =
                        (self.read_num(), self.read_num(), self.read_num(), self.read_num())
                    else {
                        break;
                    };
                    let (c1x, c1y) = if rel { (cx + x1, cy + y1) } else { (x1, y1) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    r.quad(self.map(cx, cy), self.map(c1x, c1y), self.map(nx, ny), 0);
                    last_quad = Some((c1x, c1y));
                    last_cubic = None;
                    cx = nx;
                    cy = ny;
                }
                b'T' | b't' => {
                    let rel = cmd == b't';
                    let (Some(x), Some(y)) = (self.read_num(), self.read_num()) else { break };
                    let (c1x, c1y) = last_quad.map_or((cx, cy), |(px, py)| (2.0 * cx - px, 2.0 * cy - py));
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    r.quad(self.map(cx, cy), self.map(c1x, c1y), self.map(nx, ny), 0);
                    last_quad = Some((c1x, c1y));
                    last_cubic = None;
                    cx = nx;
                    cy = ny;
                }
                b'A' | b'a' => {
                    let rel = cmd == b'a';
                    let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                        self.read_num(),
                        self.read_num(),
                        self.read_num(),
                        self.read_flag(),
                        self.read_flag(),
                        self.read_num(),
                        self.read_num(),
                    ) else {
                        break;
                    };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    self.emit_arc(r, cx, cy, rx, ry, rot, large, sweep, nx, ny);
                    cx = nx;
                    cy = ny;
                    last_cubic = None;
                    last_quad = None;
                }
                b'Z' | b'z' => {
                    if open {
                        let a = self.map(cx, cy);
                        let b = self.map(sx, sy);
                        r.edge(a.0, a.1, b.0, b.1);
                    }
                    cx = sx;
                    cy = sy;
                    open = false;
                    last_cubic = None;
                    last_quad = None;
                    cmd = 0;
                }
                _ => break,
            }

            if !self.has_number() {
                cmd = 0;
            }
        }

        if open {
            let a = self.map(cx, cy);
            let b = self.map(sx, sy);
            r.edge(a.0, a.1, b.0, b.1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_arc(
        &self,
        r: &mut Rasterizer<'_>,
        x0: f32,
        y0: f32,
        mut rx: f32,
        mut ry: f32,
        x_rot_deg: f32,
        large_arc: bool,
        sweep: bool,
        x1: f32,
        y1: f32,
    ) {
        if (x0 - x1).abs() < 1e-6 && (y0 - y1).abs() < 1e-6 {
            return;
        }
        rx = rx.abs();
        ry = ry.abs();
        if rx < 1e-6 || ry < 1e-6 {
            let a = self.map(x0, y0);
            let b = self.map(x1, y1);
            r.edge(a.0, a.1, b.0, b.1);
            return;
        }

        // W3C SVG 1.1 Implementation Notes F.6.5 / F.6.6: endpoint to center parameterization.
        let phi = x_rot_deg.to_radians();
        let (sin_p, cos_p) = phi.sin_cos();
        let dx2 = 0.5 * (x0 - x1);
        let dy2 = 0.5 * (y0 - y1);
        let x1p = cos_p * dx2 + sin_p * dy2;
        let y1p = -sin_p * dx2 + cos_p * dy2;

        let mut rx2 = rx * rx;
        let mut ry2 = ry * ry;
        let x1p2 = x1p * x1p;
        let y1p2 = y1p * y1p;
        let lambda = x1p2 / rx2 + y1p2 / ry2;
        if lambda > 1.0 {
            let s = lambda.sqrt();
            rx *= s;
            ry *= s;
            rx2 = rx * rx;
            ry2 = ry * ry;
        }

        let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
        let den = rx2 * y1p2 + ry2 * x1p2;
        let sign = if large_arc == sweep { -1.0 } else { 1.0 };
        let coef = if den > 1e-12 { sign * (num / den).sqrt() } else { 0.0 };
        let cxp = coef * (rx * y1p / ry);
        let cyp = coef * -(ry * x1p / rx);
        let cx = cos_p * cxp - sin_p * cyp + 0.5 * (x0 + x1);
        let cy = sin_p * cxp + cos_p * cyp + 0.5 * (y0 + y1);

        let vec_angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        let ux = (x1p - cxp) / rx;
        let uy = (y1p - cyp) / ry;
        let vx = (-x1p - cxp) / rx;
        let vy = (-y1p - cyp) / ry;
        let theta1 = vec_angle(1.0, 0.0, ux, uy);
        let mut dtheta = vec_angle(ux, uy, vx, vy);
        if !sweep && dtheta > 0.0 {
            dtheta -= 2.0 * PI;
        } else if sweep && dtheta < 0.0 {
            dtheta += 2.0 * PI;
        }

        let segs = ((dtheta.abs() / (0.5 * PI)).ceil() as usize).max(1);
        let dt = dtheta / segs as f32;
        let alpha = (4.0 / 3.0) * (0.25 * dt).tan();
        let xform = |u: f32, v: f32| {
            let x = cx + cos_p * (rx * u) - sin_p * (ry * v);
            let y = cy + sin_p * (rx * u) + cos_p * (ry * v);
            self.map(x, y)
        };

        let mut t0 = theta1;
        for _ in 0..segs {
            let t1 = t0 + dt;
            let (s0, c0) = t0.sin_cos();
            let (s1, c1) = t1.sin_cos();
            let p0 = xform(c0, s0);
            let p1 = xform(c0 - alpha * s0, s0 + alpha * c0);
            let p2 = xform(c1 + alpha * s1, s1 - alpha * c1);
            let p3 = xform(c1, s1);
            r.cubic(p0, p1, p2, p3, 0);
            t0 = t1;
        }
    }
}
