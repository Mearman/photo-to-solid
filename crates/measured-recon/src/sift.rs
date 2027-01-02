//! Features that look the same from other sides: places with a scale, a direction, and a descriptor (SIFT).
//!
//! Ported from `crates/sift/src/lib.rs` of WebSfM 1.2.0, and the descriptor's last step from `src/core/features/siftDescriptors.js`. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`. The method is that of Lowe, "Distinctive Image Features from Scale-Invariant Keypoints", IJCV 60(2), 2004.

// The ported loops index several layers of one pyramid at once, and are kept as upstream has them so that both stay comparable.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

use orchestrator::stereo::DESCRIPTOR_BYTES;

use crate::silhouette::Outline;
use crate::work::{ReconError, Work, finish_unit};

const N_HIST: usize = 4; // a spatial grid of 4 by 4
const N_ORI: usize = 8; // 8 orientation bins for each cell
const DESC_LEN: usize = N_HIST * N_HIST * N_ORI;
/// The distance in pixels within which a weaker keypoint counts as the same as a stronger one.
const DEDUP_RADIUS_PX: f32 = 2.0;
/// The share of the strongest direction from which another one gives a keypoint of its own.
const ORI_PEAK_RATIO: f32 = 0.8;
/// The directions that one place may have.
const ORIENTATIONS: usize = 2;
/// The contrast below which an extremum is noise.
const CONTRAST_MIN: f32 = 0.01;

/// The features of one image, the strongest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Features {
    /// Their places in pixels, with the centre of the first pixel at (0.5, 0.5).
    pub places: Vec<[f64; 2]>,
    /// The size in pixels of what each one shows.
    pub scales: Vec<f64>,
    /// Their descriptors, one after another.
    pub descriptors: Vec<[u8; DESCRIPTOR_BYTES]>,
}

/// How far inside the outline a feature has to lie, as a multiple of its scale. Closer ones see the background, against which the outline of a round solid moves as the camera does.
const CLEARANCE: f64 = 3.0;

impl Features {
    /// Leaves only the features that lie on the object and see little of its background.
    #[must_use]
    pub fn on(self, outline: &Outline) -> Self {
        let kept = |at: &usize| outline.at(self.places[*at]) <= -CLEARANCE * self.scales[*at];
        let kept: Vec<usize> = (0..self.places.len()).filter(kept).collect();
        Self {
            places: kept.iter().map(|at| self.places[*at]).collect(),
            scales: kept.iter().map(|at| self.scales[*at]).collect(),
            descriptors: kept.iter().map(|at| self.descriptors[*at]).collect(),
        }
    }
}

/// Finds up to `count` features of an image given as brightness from 0 to 1. Each halving of the image is one work unit.
///
/// # Errors
/// Returns that the work was stopped.
pub fn detect(
    grey: &[f32],
    width: usize,
    height: usize,
    count: usize,
    work: &dyn Work,
) -> Result<Features, ReconError> {
    let mut found = sift_keypoints(grey, width, height, CONTRAST_MIN, ORIENTATIONS, work)?;
    found.sort_by(|one, two| two.response.total_cmp(&one.response));
    let mut found = suppress_duplicate_positions(found, DEDUP_RADIUS_PX);
    found.truncate(count);
    let mut features = Features::default();
    for keypoint in found {
        // Upstream counts from the centre of the first pixel.
        features
            .places
            .push([f64::from(keypoint.x) + 0.5, f64::from(keypoint.y) + 0.5]);
        features.scales.push(f64::from(keypoint.scale));
        features.descriptors.push(root(&keypoint.desc));
    }
    Ok(features)
}

/// The square roots of a descriptor's shares, as bytes. Their distance is less swayed by a few large entries.
fn root(descriptor: &[f32; DESC_LEN]) -> [u8; DESCRIPTOR_BYTES] {
    let sum: f32 = descriptor.iter().sum();
    descriptor.map(|entry| {
        if sum > 0.0 {
            ((entry / sum).sqrt() * 512.0).round().min(255.0) as u8
        } else {
            0
        }
    })
}

fn suppress_duplicate_positions(kps: Vec<Kp>, radius: f32) -> Vec<Kp> {
    if kps.is_empty() {
        return kps;
    }
    let r2 = radius * radius;
    let cell = radius.max(1.0);
    let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> =
        std::collections::HashMap::new();
    let mut kept: Vec<Kp> = Vec::with_capacity(kps.len());
    for kp in kps {
        let cx = (kp.x / cell).floor() as i32;
        let cy = (kp.y / cell).floor() as i32;
        let mut dup = false;
        'search: for gx in cx - 1..=cx + 1 {
            for gy in cy - 1..=cy + 1 {
                if let Some(idxs) = grid.get(&(gx, gy)) {
                    for &i in idxs {
                        if is_sibling(&kept[i], &kp) {
                            continue;
                        }
                        let dx = kept[i].x - kp.x;
                        let dy = kept[i].y - kp.y;
                        if dx * dx + dy * dy <= r2 {
                            dup = true;
                            break 'search;
                        }
                    }
                }
            }
        }
        if dup {
            continue;
        }
        let idx = kept.len();
        grid.entry((cx, cy)).or_default().push(idx);
        kept.push(kp);
    }
    kept
}

/// Same extremum, different orientation: x, y and scale are copied verbatim from one
/// refined extremum, so exact float equality is the identity test.
fn is_sibling(a: &Kp, b: &Kp) -> bool {
    a.x == b.x && a.y == b.y && a.scale == b.scale
}

struct Kp {
    x: f32,
    y: f32,
    scale: f32,
    response: f32,
    desc: [f32; DESC_LEN],
}

// ── Image helpers ─────────────────────────────────────────────────────────────

fn clampi(v: i32, lo: i32, hi: i32) -> i32 {
    v.max(lo).min(hi)
}

fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil().max(1.0) as i32;
    let mut k = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f32;
    for i in -radius..=radius {
        let v = (-(i * i) as f32 / (2.0 * sigma * sigma)).exp();
        k.push(v);
        sum += v;
    }
    for v in k.iter_mut() {
        *v /= sum;
    }
    k
}

fn fma_scaled(acc: &mut [f32], src: &[f32], kv: f32) {
    let n = acc.len().min(src.len());
    for i in 0..n {
        acc[i] += src[i] * kv;
    }
}

/// One clamp-to-edge convolution tap sum at `x` — used only for the ≤`radius`
/// border columns, where the clamp makes the read index data-dependent.
fn conv_clamped(row: &[f32], w: usize, x: usize, k: &[f32], radius: usize) -> f32 {
    let mut acc = 0.0f32;
    for (ki, &kv) in k.iter().enumerate() {
        let sx = clampi(x as i32 + ki as i32 - radius as i32, 0, w as i32 - 1) as usize;
        acc += row[sx] * kv;
    }
    acc
}

/// Horizontal convolution of the interior columns `radius..w-radius`, where every
/// tap is in-bounds and the clamp drops out — so the window reads are contiguous and
fn conv_row_interior(row: &[f32], out: &mut [f32], k: &[f32], radius: usize) {
    let w = row.len();
    if w < 2 * radius + 1 {
        return;
    }
    for x in radius..w - radius {
        let mut acc = 0.0f32;
        for (ki, &kv) in k.iter().enumerate() {
            acc += row[x - radius + ki] * kv;
        }
        out[x] = acc;
    }
}

/// Separable Gaussian blur with clamp-to-edge borders.
///
/// Both passes are split into clamped borders (scalar, ≤`radius` rows/columns) and an
/// unclamped interior (contiguous, vectorised). The vertical pass accumulates into a
/// single row buffer with the clamp hoisted out of the inner loop, which also keeps
/// only one source row in flight instead of `2·radius+1` rows strided across the image.
fn blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let k = gaussian_kernel(sigma);
    let radius = k.len() / 2;

    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let orow = &mut tmp[y * w..(y + 1) * w];
        let lo = radius.min(w);
        let hi = w.saturating_sub(radius).max(lo);
        for x in 0..lo {
            orow[x] = conv_clamped(row, w, x, &k, radius);
        }
        for x in hi..w {
            orow[x] = conv_clamped(row, w, x, &k, radius);
        }
        conv_row_interior(row, orow, &k, radius);
    }

    let mut out = vec![0f32; w * h];
    let mut accrow = vec![0f32; w];
    for y in 0..h {
        accrow.iter_mut().for_each(|v| *v = 0.0);
        for (ki, &kv) in k.iter().enumerate() {
            let sy = clampi(y as i32 + ki as i32 - radius as i32, 0, h as i32 - 1) as usize;
            fma_scaled(&mut accrow, &tmp[sy * w..(sy + 1) * w], kv);
        }
        out[y * w..(y + 1) * w].copy_from_slice(&accrow);
    }
    out
}

/// Halve resolution by taking every other pixel.
fn downsample(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let nw = w / 2;
    let nh = h / 2;
    let mut out = vec![0f32; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            out[y * nw + x] = src[(y * 2) * w + (x * 2)];
        }
    }
    (out, nw, nh)
}

// ── Orientation ───────────────────────────────────────────────────────────────

/// Orientations at (kx, ky) in `gauss`: the dominant one first, then up to
/// `max_n - 1` further peaks (see `orientation_peaks`).
fn compute_orientations(
    gauss: &[f32],
    w: usize,
    h: usize,
    kx: f32,
    ky: f32,
    scale: f32,
    max_n: usize,
) -> Vec<f32> {
    orientation_peaks(&orientation_histogram(gauss, w, h, kx, ky, scale), max_n)
}

/// The pixel around which the windows of a keypoint are walked, and the keypoint's offset from it.
fn window_anchor(kx: f32, ky: f32) -> (i32, i32, f32, f32) {
    let (cx, cy) = (kx.round() as i32, ky.round() as i32);
    (cx, cy, kx - cx as f32, ky - cy as f32)
}

/// 36-bin, Gaussian-weighted, 6x-smoothed gradient-orientation histogram.
fn orientation_histogram(
    gauss: &[f32],
    w: usize,
    h: usize,
    kx: f32,
    ky: f32,
    scale: f32,
) -> [f32; 36] {
    let radius = (3.0 * scale).round().max(1.0) as i32;
    let sigma_sq = (1.5 * scale) * (1.5 * scale);
    let mut hist = [0.0f32; 36];
    // Pixels around the anchor, weighed by their distance from the keypoint.
    let (cx, cy, fx, fy) = window_anchor(kx, ky);

    for dy in -radius..=radius {
        let py = cy + dy;
        if py < 1 || py >= h as i32 - 1 {
            continue;
        }
        for dx in -radius..=radius {
            let px = cx + dx;
            if px < 1 || px >= w as i32 - 1 {
                continue;
            }

            let gx =
                gauss[py as usize * w + px as usize + 1] - gauss[py as usize * w + px as usize - 1];
            let gy = gauss[(py as usize + 1) * w + px as usize]
                - gauss[(py as usize - 1) * w + px as usize];
            let mag = (gx * gx + gy * gy).sqrt();
            let ori = gy.atan2(gx); // -π..π

            let (ddx, ddy) = (dx as f32 - fx, dy as f32 - fy);
            let dist_sq = ddx * ddx + ddy * ddy;
            let weight = (-dist_sq / (2.0 * sigma_sq)).exp();

            let bin_f = (ori + std::f32::consts::PI) / (2.0 * std::f32::consts::PI) * 36.0;
            let bin = (bin_f as usize).min(35);
            hist[bin] += mag * weight;
        }
    }

    // Smooth histogram 6 times with a [0.25, 0.5, 0.25] kernel.
    for _ in 0..6 {
        let h0 = hist;
        for i in 0..36 {
            hist[i] = 0.25 * h0[(i + 35) % 36] + 0.50 * h0[i] + 0.25 * h0[(i + 1) % 36];
        }
    }

    hist
}

/// Dominant orientation (global maximum, first bin on ties: unchanged from the
/// single-orientation detector), then the other strict local maxima reaching
/// ORI_PEAK_RATIO x the dominant value, strongest first, up to `max_n` in total.
/// Each angle is sub-bin interpolated with a parabola through its neighbours.
fn orientation_peaks(hist: &[f32; 36], max_n: usize) -> Vec<f32> {
    let (peak_bin, peak_val) =
        hist.iter().enumerate().fold(
            (0, 0.0f32),
            |(bi, bv), (i, &v)| if v > bv { (i, v) } else { (bi, bv) },
        );
    let mut out = vec![peak_angle(hist, peak_bin)];
    if max_n > 1 {
        let mut extra: Vec<(usize, f32)> = (0..36)
            .filter(|&i| {
                i != peak_bin
                    && hist[i] > hist[(i + 35) % 36]
                    && hist[i] > hist[(i + 1) % 36]
                    && hist[i] >= ORI_PEAK_RATIO * peak_val
            })
            .map(|i| (i, hist[i]))
            .collect();
        extra.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        out.extend(
            extra
                .into_iter()
                .take(max_n - 1)
                .map(|(i, _)| peak_angle(hist, i)),
        );
    }
    out
}

/// Sub-bin interpolated angle (radians, -pi..pi) of histogram peak `bin`.
fn peak_angle(hist: &[f32; 36], bin: usize) -> f32 {
    let peak_val = hist[bin];
    let l = hist[(bin + 35) % 36];
    let r = hist[(bin + 1) % 36];
    let denom = l - 2.0 * peak_val + r;
    let offset = if denom.abs() > 1e-6 {
        0.5 * (l - r) / denom
    } else {
        0.0
    };

    ((bin as f32 + 0.5 + offset) / 36.0) * 2.0 * std::f32::consts::PI - std::f32::consts::PI
}

// ── Descriptor ────────────────────────────────────────────────────────────────

/// Compute the 128-d SIFT descriptor for a keypoint.
///
/// Samples a 4×4 grid of 4×4-pixel cells from `gauss` around (kx, ky),
/// rotated by `angle`, and builds an 8-bin gradient histogram per cell.
/// The result is L2-normalised, clamped at 0.2, and re-normalised.
fn compute_descriptor(
    gauss: &[f32],
    w: usize,
    h: usize,
    kx: f32,
    ky: f32,
    scale: f32,
    angle: f32,
) -> [f32; DESC_LEN] {
    let hist_width = 3.0 * scale; // pixels per histogram cell
    let half = N_HIST as f32 / 2.0; // 2.0

    let cos_t = angle.cos();
    let sin_t = angle.sin();

    // Radius of the sampling window (rotate-safe)
    let radius = (hist_width * (half + 0.5) * std::f32::consts::SQRT_2).ceil() as i32;
    let sigma_sq = (half * hist_width) * (half * hist_width);

    let mut hist = [0.0f32; DESC_LEN];
    // The grid is centred on the keypoint: pixels around the anchor, each placed by its
    // offset from (kx, ky) (window_anchor).
    let (cx, cy, fx, fy) = window_anchor(kx, ky);

    for dy in -radius..=radius {
        let py = cy + dy;
        if py < 1 || py >= h as i32 - 1 {
            continue;
        }
        for dx in -radius..=radius {
            let px = cx + dx;
            if px < 1 || px >= w as i32 - 1 {
                continue;
            }

            // Rotate into the keypoint's reference frame, normalise by cell width.
            let dx_f = dx as f32 - fx;
            let dy_f = dy as f32 - fy;
            let rx = (cos_t * dx_f + sin_t * dy_f) / hist_width;
            let ry = (-sin_t * dx_f + cos_t * dy_f) / hist_width;

            if rx < -(half + 1.0) || rx >= half + 1.0 || ry < -(half + 1.0) || ry >= half + 1.0 {
                continue;
            }

            let gx =
                gauss[py as usize * w + px as usize + 1] - gauss[py as usize * w + px as usize - 1];
            let gy = gauss[(py as usize + 1) * w + px as usize]
                - gauss[(py as usize - 1) * w + px as usize];
            let mag = (gx * gx + gy * gy).sqrt();

            // Gradient orientation relative to the keypoint's angle.
            let ori = (gy.atan2(gx) - angle).rem_euclid(2.0 * std::f32::consts::PI)
                / (2.0 * std::f32::consts::PI)
                * N_ORI as f32;

            // Gaussian weight over the whole descriptor window.
            let w_exp = (-(dx_f * dx_f + dy_f * dy_f) / (2.0 * sigma_sq)).exp();
            let contrib = mag * w_exp;

            // Trilinear interpolation into the histogram array.
            let rx0 = rx + half - 0.5;
            let ry0 = ry + half - 0.5;

            let rxi = rx0.floor() as i32;
            let ryi = ry0.floor() as i32;
            let oi = ori.floor() as i32;

            let rxw = rx0 - rxi as f32;
            let ryw = ry0 - ryi as f32;
            let ow = ori - oi as f32;

            for dr in 0..2i32 {
                let wr = if dr == 0 { 1.0 - ryw } else { ryw };
                let ri = ryi + dr;
                if ri < 0 || ri >= N_HIST as i32 {
                    continue;
                }
                for dc in 0..2i32 {
                    let wc = if dc == 0 { 1.0 - rxw } else { rxw };
                    let ci = rxi + dc;
                    if ci < 0 || ci >= N_HIST as i32 {
                        continue;
                    }
                    for do_ in 0..2i32 {
                        let wo = if do_ == 0 { 1.0 - ow } else { ow };
                        let obi = ((oi + do_) as usize).rem_euclid(N_ORI);
                        let idx = (ri as usize * N_HIST + ci as usize) * N_ORI + obi;
                        hist[idx] += contrib * wr * wc * wo;
                    }
                }
            }
        }
    }

    // L2-normalise → clamp → re-normalise
    let norm = hist.iter().map(|&v| v * v).sum::<f32>().sqrt().max(1e-10);
    for v in hist.iter_mut() {
        *v /= norm;
    }
    for v in hist.iter_mut() {
        *v = v.min(0.2);
    }
    let norm2 = hist.iter().map(|&v| v * v).sum::<f32>().sqrt().max(1e-10);
    for v in hist.iter_mut() {
        *v /= norm2;
    }

    hist
}

// ── Detection + description ───────────────────────────────────────────────────

/// Solve a 3×3 linear system `A · x = b` by Cramer's rule.
/// Returns `None` for a (near-)singular matrix.
fn solve3(a: [[f32; 3]; 3], b: [f32; 3]) -> Option<[f32; 3]> {
    let det3 = |m: &[[f32; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let det = det3(&a);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let mut out = [0f32; 3];
    for c in 0..3 {
        let mut m = a;
        for r in 0..3 {
            m[r][c] = b[r];
        }
        out[c] = det3(&m) * inv;
    }
    Some(out)
}

/// What [`refine_extremum`] finds: the column and row in the octave, the layer, the contrast, and the sample.
type Refined = (f32, f32, f32, f32, (usize, usize, usize));

/// Refine a discrete DoG extremum to sub-pixel / sub-scale position via the
/// standard Lowe quadratic fit (Lowe §4). Iteratively fits a 3D quadratic to
/// the DoG around `(x0, y0, s0)` and solves `H · offset = -gradient` for the
/// peak; if the offset exceeds half a sample the search re-centres on the
/// nearest neighbour and retries. Returns the refined octave-local `(x, y)`,
/// the fractional scale-layer index, the interpolated DoG contrast and the sample
/// it converged at `(x, y, layer)`, or `None` if it walks outside the valid
/// interior or fails to converge.
fn refine_extremum(
    dog: &[Vec<f32>],
    w: usize,
    h: usize,
    x0: usize,
    y0: usize,
    s0: usize,
) -> Option<Refined> {
    const MAX_ITERS: usize = 5;
    let s_lo = 1i32;
    let s_hi = dog.len() as i32 - 2;

    let mut x = x0 as i32;
    let mut y = y0 as i32;
    let mut s = s0 as i32;

    for _ in 0..MAX_ITERS {
        let (xi, yi, si) = (x as usize, y as usize, s as usize);
        let at = |ss: usize, yy: usize, xx: usize| dog[ss][yy * w + xx];
        let c = at(si, yi, xi);

        // 3D gradient (central differences in x, y, scale).
        let gx = 0.5 * (at(si, yi, xi + 1) - at(si, yi, xi - 1));
        let gy = 0.5 * (at(si, yi + 1, xi) - at(si, yi - 1, xi));
        let gs = 0.5 * (at(si + 1, yi, xi) - at(si - 1, yi, xi));

        // 3D Hessian.
        let dxx = at(si, yi, xi + 1) + at(si, yi, xi - 1) - 2.0 * c;
        let dyy = at(si, yi + 1, xi) + at(si, yi - 1, xi) - 2.0 * c;
        let dss = at(si + 1, yi, xi) + at(si - 1, yi, xi) - 2.0 * c;
        let dxy = 0.25
            * (at(si, yi + 1, xi + 1) - at(si, yi + 1, xi - 1) - at(si, yi - 1, xi + 1)
                + at(si, yi - 1, xi - 1));
        let dxs = 0.25
            * (at(si + 1, yi, xi + 1) - at(si + 1, yi, xi - 1) - at(si - 1, yi, xi + 1)
                + at(si - 1, yi, xi - 1));
        let dys = 0.25
            * (at(si + 1, yi + 1, xi) - at(si + 1, yi - 1, xi) - at(si - 1, yi + 1, xi)
                + at(si - 1, yi - 1, xi));

        let offset = solve3(
            [[dxx, dxy, dxs], [dxy, dyy, dys], [dxs, dys, dss]],
            [-gx, -gy, -gs],
        )?;
        let (ox, oy, os) = (offset[0], offset[1], offset[2]);

        // Converged: peak lies within half a sample of the current point.
        if ox.abs() < 0.5 && oy.abs() < 0.5 && os.abs() < 0.5 {
            let contrast = c + 0.5 * (gx * ox + gy * oy + gs * os);
            return Some((
                xi as f32 + ox,
                yi as f32 + oy,
                si as f32 + os,
                contrast,
                (xi, yi, si),
            ));
        }

        // Otherwise re-centre on the nearest sample and retry.
        if ox > 0.5 {
            x += 1;
        } else if ox < -0.5 {
            x -= 1;
        }
        if oy > 0.5 {
            y += 1;
        } else if oy < -0.5 {
            y -= 1;
        }
        if os > 0.5 {
            s += 1;
        } else if os < -0.5 {
            s -= 1;
        }

        if x < 1 || x >= w as i32 - 1 || y < 1 || y >= h as i32 - 1 || s < s_lo || s > s_hi {
            return None;
        }
    }
    None
}

fn sift_keypoints(
    gray: &[f32],
    width: usize,
    height: usize,
    contrast_threshold: f32,
    max_orientations: usize,
    work: &dyn Work,
) -> Result<Vec<Kp>, ReconError> {
    let scales_per_octave = 3usize;
    let k = 2f32.powf(1.0 / scales_per_octave as f32);
    let sigma0 = 1.6f32;
    let num_gauss = scales_per_octave + 3; // one extra on each end for clean DoG
    let max_octaves = 5usize;
    let edge_threshold = 10.0f32;

    let mut kps = Vec::new();
    // The samples refinement converged at, per octave: two discrete extrema that walk to
    // the same one would give bit-identical keypoints, which the near-duplicate pass
    // takes for orientation siblings and the ratio test for an ambiguous match.
    let mut converged: std::collections::HashSet<(usize, usize, usize)> =
        std::collections::HashSet::new();
    let mut cur = gray.to_vec();
    let mut w = width;
    let mut h = height;

    for octave in 0..max_octaves {
        if w < 16 || h < 16 {
            break;
        }

        let scale_factor = (1usize << octave) as f32;
        converged.clear();

        // Gaussian scale-space for this octave, built INCREMENTALLY: level i is level
        // i-1 blurred by just the increment that takes σ_{i-1} → σ_i, rather than the
        // octave base re-blurred by the full σ_i. Gaussians compose in quadrature
        // (blur(σa)∘blur(σb) ≡ blur(√(σa²+σb²))), so the levels are the same, but the
        // increments are √(k²−1) ≈ 0.77× the absolute sigmas and the kernel radius is
        // 3σ — which cuts the octave from ~124 taps to ~82 (~71 for octaves 1+).
        //
        // The octave base already carries σ0: octave 0's is the σ0-blurred input, and
        // octaves 1+ inherit it from `gauss[scales_per_octave]` (σ = σ0·k³ = 2σ0)
        // halved by `downsample`. So level 0 IS the base — do not blur it again.
        let mut gauss: Vec<Vec<f32>> = Vec::with_capacity(num_gauss);
        gauss.push(if octave == 0 {
            blur(&cur, w, h, sigma0)
        } else {
            cur.clone()
        });
        for i in 1..num_gauss {
            let sigma_prev = sigma0 * k.powi(i as i32 - 1);
            let increment = sigma_prev * (k * k - 1.0).sqrt();
            let prev = &gauss[i - 1];
            gauss.push(blur(prev, w, h, increment));
        }

        // Difference of Gaussians.
        let mut dog: Vec<Vec<f32>> = Vec::with_capacity(num_gauss - 1);
        for i in 0..num_gauss - 1 {
            let mut d = vec![0f32; w * h];
            for p in 0..w * h {
                d[p] = gauss[i + 1][p] - gauss[i][p];
            }
            dog.push(d);
        }

        // Scan interior DoG layers for scale-space extrema.
        for s in 1..dog.len() - 1 {
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let v = dog[s][y * w + x];
                    if v.abs() < contrast_threshold {
                        continue;
                    }

                    // 26-neighbour extremum check.
                    let mut is_max = true;
                    let mut is_min = true;
                    'cmp: for ds in -1i32..=1 {
                        let layer = &dog[(s as i32 + ds) as usize];
                        for dy in -1i32..=1 {
                            for dx in -1i32..=1 {
                                if ds == 0 && dy == 0 && dx == 0 {
                                    continue;
                                }
                                let nv = layer
                                    [((y as i32 + dy) as usize) * w + (x as i32 + dx) as usize];
                                if nv >= v {
                                    is_max = false;
                                }
                                if nv <= v {
                                    is_min = false;
                                }
                                if !is_max && !is_min {
                                    break 'cmp;
                                }
                            }
                        }
                    }
                    if !(is_max || is_min) {
                        continue;
                    }

                    // Sub-pixel / sub-scale localization: fit a 3D quadratic to
                    // the DoG around the discrete extremum and solve for the
                    // true peak offset.
                    let (rx, ry, rs, contrast, at) = match refine_extremum(&dog, w, h, x, y, s) {
                        Some(r) => r,
                        None => continue, // failed to converge inside the volume
                    };
                    // Low-contrast rejection on the *interpolated* DoG value.
                    if contrast.abs() < contrast_threshold {
                        continue;
                    }
                    // One keypoint per converged sample, with the edge test, orientation, and descriptor at it.
                    if !converged.insert(at) {
                        continue;
                    }
                    let (x, y, s) = at;

                    // Edge-response rejection (2×2 spatial Hessian of the DoG), at the
                    // sample above, as the orientation and descriptor below read its layer.
                    let c = dog[s][y * w + x];
                    let dxx = dog[s][y * w + x + 1] + dog[s][y * w + x - 1] - 2.0 * c;
                    let dyy = dog[s][(y + 1) * w + x] + dog[s][(y - 1) * w + x] - 2.0 * c;
                    let dxy = (dog[s][(y + 1) * w + x + 1]
                        - dog[s][(y + 1) * w + x - 1]
                        - dog[s][(y - 1) * w + x + 1]
                        + dog[s][(y - 1) * w + x - 1])
                        * 0.25;
                    let tr = dxx + dyy;
                    let det = dxx * dyy - dxy * dxy;
                    if det <= 0.0 {
                        continue;
                    }
                    let r = edge_threshold;
                    if tr * tr / det >= (r + 1.0) * (r + 1.0) / r {
                        continue;
                    }

                    // Refined octave-local position and (fractional) scale.
                    let kx = rx;
                    let ky = ry;
                    let kscale = sigma0 * k.powf(rs);

                    // One keypoint per orientation; siblings share x/y/scale/response.
                    let angles =
                        compute_orientations(&gauss[s], w, h, kx, ky, kscale, max_orientations);
                    for angle in angles {
                        let desc = compute_descriptor(&gauss[s], w, h, kx, ky, kscale, angle);
                        kps.push(Kp {
                            x: kx * scale_factor,
                            y: ky * scale_factor,
                            scale: kscale * scale_factor,
                            response: contrast.abs(),
                            desc,
                        });
                    }
                }
            }
        }

        // Next octave's base is the octave's mid-point Gaussian, halved.
        let (ds, nw, nh) = downsample(&gauss[scales_per_octave], w, h);
        finish_unit(work)?;
        cur = ds;
        w = nw;
        h = nh;
    }

    Ok(kps)
}
