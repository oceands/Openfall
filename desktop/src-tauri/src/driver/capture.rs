use crate::driver::DriverError;
use crate::protocol::Bounds;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ExtendedColorType, RgbaImage};
use sha2::{Digest, Sha256};

pub const MAX_FRAME_WIDTH: u32 = 1920;
pub const DEFAULT_JPEG_QUALITY: u8 = 75;
pub const GRID_COLS: usize = 16;
pub const GRID_ROWS: usize = 9;
pub const TOTAL_GRID_CELLS: usize = GRID_COLS * GRID_ROWS;

#[derive(Debug, Clone)]
pub struct ProcessedFrame {
    pub width: u32,
    pub height: u32,
    pub frame_hash: String,
    pub jpeg_bytes: Option<Vec<u8>>,
    pub changed_regions: Vec<Bounds>,
    pub filtered_animated_banner: bool,
}

/// Downscales an RGBA8 buffer so `width <= 1920` while preserving aspect ratio.
pub fn downscale_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(u32, u32, Vec<u8>), DriverError> {
    if width == 0 || height == 0 {
        return Err(DriverError::CaptureFailed("zero frame dimensions".to_string()));
    }
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| DriverError::CaptureFailed("frame dimensions overflow".to_string()))?;
    if rgba.len() != expected_len {
        return Err(DriverError::CaptureFailed(format!(
            "RGBA buffer length {} != expected {}",
            rgba.len(),
            expected_len
        )));
    }

    if width <= MAX_FRAME_WIDTH {
        return Ok((width, height, rgba.to_vec()));
    }

    let new_w = MAX_FRAME_WIDTH;
    let new_h = (((height as u64) * (MAX_FRAME_WIDTH as u64)) / (width as u64)).max(1) as u32;
    let img = RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| DriverError::CaptureFailed("invalid RGBA image buffer".to_string()))?;
    let resized = image::imageops::resize(&img, new_w, new_h, FilterType::Triangle);
    Ok((new_w, new_h, resized.into_raw()))
}

pub fn encode_rgba_as_jpeg(
    width: u32,
    height: u32,
    rgba: &[u8],
    quality: u8,
) -> Result<Vec<u8>, DriverError> {
    let px_count = (width as usize) * (height as usize);
    if rgba.len() != px_count * 4 {
        return Err(DriverError::CaptureFailed(
            "RGBA length mismatch during JPEG encode".to_string(),
        ));
    }
    let mut rgb = Vec::with_capacity(px_count * 3);
    for chunk in rgba.chunks_exact(4) {
        rgb.push(chunk[0]);
        rgb.push(chunk[1]);
        rgb.push(chunk[2]);
    }
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| DriverError::CaptureFailed(format!("JPEG encode failed: {e}")))?;
    Ok(out)
}

fn compute_cell_hashes(width: u32, height: u32, rgba: &[u8]) -> [u64; TOTAL_GRID_CELLS] {
    let mut hashes = [0xcbf2_9ce4_8422_2325_u64; TOTAL_GRID_CELLS];
    let w = width as usize;
    let h = height as usize;
    let step_x = (w / 128).max(1);
    let step_y = (h / 72).max(1);

    for y in (0..h).step_by(step_y) {
        let gy = ((y * GRID_ROWS) / h).min(GRID_ROWS - 1);
        let row_offset = y * w * 4;
        for x in (0..w).step_by(step_x) {
            let gx = ((x * GRID_COLS) / w).min(GRID_COLS - 1);
            let idx = gy * GRID_COLS + gx;
            let p = row_offset + x * 4;
            // Quantize top 5 bits per channel to avoid minor dithering noise triggering churn
            let r = (rgba[p] >> 3) as u64;
            let g = (rgba[p + 1] >> 3) as u64;
            let b = (rgba[p + 2] >> 3) as u64;
            let sample = (r << 10) | (g << 5) | b;
            hashes[idx] ^= sample;
            hashes[idx] = hashes[idx].wrapping_mul(0x0100_0000_01b3);
        }
    }
    hashes
}

pub fn compute_dhash64(width: u32, height: u32, rgba: &[u8]) -> u64 {
    let w = width as usize;
    let h = height as usize;
    let mut grid = [0u8; 9 * 8];
    for row in 0..8 {
        let sy = ((row * h) / 8).min(h - 1);
        for col in 0..9 {
            let sx = ((col * w) / 9).min(w - 1);
            let p = (sy * w + sx) * 4;
            let luma = ((rgba[p] as u16 * 30 + rgba[p + 1] as u16 * 59 + rgba[p + 2] as u16 * 11)
                / 100) as u8;
            grid[row * 9 + col] = luma;
        }
    }
    let mut hash = 0u64;
    for row in 0..8 {
        for col in 0..8 {
            let bit_idx = row * 8 + col;
            if grid[row * 9 + col] > grid[row * 9 + col + 1] {
                hash |= 1u64 << bit_idx;
            }
        }
    }
    hash
}

fn cell_bounds(cell_idx: usize, width: u32, height: u32) -> Bounds {
    let gx = cell_idx % GRID_COLS;
    let gy = cell_idx / GRID_COLS;
    let cell_w = (width as f64) / (GRID_COLS as f64);
    let cell_h = (height as f64) / (GRID_ROWS as f64);
    Bounds {
        x: (gx as f64) * cell_w,
        y: (gy as f64) * cell_h,
        w: cell_w,
        h: cell_h,
    }
}

/// Stateful capture pipeline providing:
/// 1. Width <= 1920 downscaling
/// 2. Busy-screen animated-banner filter (<15% high-frequency churn suppression)
/// 3. Change-gating via grid/dHash comparison
/// 4. JPEG encoding via `image` crate
#[derive(Debug)]
pub struct CapturePipeline {
    prev_cells: Option<[u64; TOTAL_GRID_CELLS]>,
    last_sent_cells: Option<[u64; TOTAL_GRID_CELLS]>,
    last_sent_dhash: Option<u64>,
    last_sent_hash_hex: Option<String>,
    churn_counts: [u8; TOTAL_GRID_CELLS],
}

impl Default for CapturePipeline {
    fn default() -> Self {
        Self {
            prev_cells: None,
            last_sent_cells: None,
            last_sent_dhash: None,
            last_sent_hash_hex: None,
            churn_counts: [0u8; TOTAL_GRID_CELLS],
        }
    }
}

impl CapturePipeline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn process_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<ProcessedFrame, DriverError> {
        let (w, h, scaled) = downscale_rgba(width, height, rgba)?;
        let cells = compute_cell_hashes(w, h, &scaled);
        let dhash = compute_dhash64(w, h, &scaled);

        let mut hasher = Sha256::new();
        hasher.update(w.to_be_bytes());
        hasher.update(h.to_be_bytes());
        for c in &cells {
            hasher.update(c.to_be_bytes());
        }
        let frame_hash = hex::encode(&hasher.finalize()[..16]);

        // First frame is always sent.
        if self.prev_cells.is_none() || self.last_sent_cells.is_none() {
            self.prev_cells = Some(cells);
            self.last_sent_cells = Some(cells);
            self.last_sent_dhash = Some(dhash);
            self.last_sent_hash_hex = Some(frame_hash.clone());
            let jpeg = encode_rgba_as_jpeg(w, h, &scaled, DEFAULT_JPEG_QUALITY)?;
            return Ok(ProcessedFrame {
                width: w,
                height: h,
                frame_hash,
                jpeg_bytes: Some(jpeg),
                changed_regions: vec![Bounds {
                    x: 0.0,
                    y: 0.0,
                    w: w as f64,
                    h: h as f64,
                }],
                filtered_animated_banner: false,
            });
        }

        let prev = self.prev_cells.unwrap();
        let last_sent = self.last_sent_cells.unwrap();

        let mut changed_vs_prev = [false; TOTAL_GRID_CELLS];
        for i in 0..TOTAL_GRID_CELLS {
            if cells[i] != prev[i] {
                changed_vs_prev[i] = true;
                self.churn_counts[i] = self.churn_counts[i].saturating_add(1).min(8);
            } else {
                self.churn_counts[i] = self.churn_counts[i].saturating_sub(1);
            }
        }
        self.prev_cells = Some(cells);

        // Identify cells that differ from the last transmitted frame
        let mut banner_only_count = 0usize;
        let mut meaningful_changed_cells = Vec::new();
        for i in 0..TOTAL_GRID_CELLS {
            if cells[i] != last_sent[i] {
                if self.churn_counts[i] >= 3 {
                    banner_only_count += 1;
                } else {
                    meaningful_changed_cells.push(i);
                }
            }
        }

        // Small-region (<15% area) high-frequency animated banner suppression
        let max_banner_cells = (TOTAL_GRID_CELLS * 15) / 100;
        if meaningful_changed_cells.is_empty()
            && banner_only_count > 0
            && banner_only_count <= max_banner_cells
        {
            return Ok(ProcessedFrame {
                width: w,
                height: h,
                frame_hash: self.last_sent_hash_hex.clone().unwrap_or(frame_hash),
                jpeg_bytes: None,
                changed_regions: Vec::new(),
                filtered_animated_banner: true,
            });
        }

        // Exact identical frame change-gating
        if meaningful_changed_cells.is_empty()
            && banner_only_count == 0
            && self.last_sent_dhash == Some(dhash)
        {
            return Ok(ProcessedFrame {
                width: w,
                height: h,
                frame_hash,
                jpeg_bytes: None,
                changed_regions: Vec::new(),
                filtered_animated_banner: false,
            });
        }

        let changed_regions: Vec<Bounds> = if meaningful_changed_cells.is_empty() {
            (0..TOTAL_GRID_CELLS)
                .filter(|&i| cells[i] != last_sent[i])
                .map(|i| cell_bounds(i, w, h))
                .collect()
        } else {
            meaningful_changed_cells
                .iter()
                .map(|&i| cell_bounds(i, w, h))
                .collect()
        };

        self.last_sent_cells = Some(cells);
        self.last_sent_dhash = Some(dhash);
        self.last_sent_hash_hex = Some(frame_hash.clone());

        let jpeg = encode_rgba_as_jpeg(w, h, &scaled, DEFAULT_JPEG_QUALITY)?;
        Ok(ProcessedFrame {
            width: w,
            height: h,
            frame_hash,
            jpeg_bytes: Some(jpeg),
            changed_regions,
            filtered_animated_banner: false,
        })
    }
}
