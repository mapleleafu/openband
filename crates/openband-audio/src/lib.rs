pub mod opus;

pub use opus::OpusDecoder;

/// Exact 3x upsampler (16 kHz -> 48 kHz) using Catmull-Rom cubic interpolation.
#[derive(Debug, Default)]
pub struct Upsampler16To48 {
    hist: [f32; 4],
    primed: usize,
}

impl Upsampler16To48 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.hist = [0.0; 4];
        self.primed = 0;
    }

    /// Convert 16 kHz `i16` mono samples into 48 kHz `f32` mono samples (`[-1.0, 1.0]`).
    pub fn process_i16(&mut self, input: &[i16], out: &mut Vec<f32>) {
        out.reserve(input.len() * 3);
        for &s in input {
            let x = (s as f32) / 32768.0;
            self.hist[0] = self.hist[1];
            self.hist[1] = self.hist[2];
            self.hist[2] = self.hist[3];
            self.hist[3] = x;

            if self.primed < 3 {
                self.primed += 1;
                out.push(x);
                out.push(x);
                out.push(x);
                continue;
            }

            let y0 = self.hist[0];
            let y1 = self.hist[1];
            let y2 = self.hist[2];
            let y3 = self.hist[3];

            // Output samples at t = 0, 1/3, 2/3 between y1 and y2.
            out.push(y1.clamp(-1.0, 1.0));
            out.push(catmull_rom(y0, y1, y2, y3, 1.0 / 3.0).clamp(-1.0, 1.0));
            out.push(catmull_rom(y0, y1, y2, y3, 2.0 / 3.0).clamp(-1.0, 1.0));
        }
    }
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsampler_produces_exact_3x_length() {
        let mut up = Upsampler16To48::new();
        let input: Vec<i16> = (0..320).map(|i| ((i as f32 * 0.1).sin() * 10000.0) as i16).collect();
        let mut out = Vec::new();
        up.process_i16(&input, &mut out);
        assert_eq!(out.len(), 960);
        assert!(out.iter().all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0));
    }

    #[test]
    fn opus_decoder_initializes_if_libopus_present() {
        if let Ok(mut dec) = OpusDecoder::new(16000, 1) {
            // Decode an Opus silence frame (0xB8 0xFF 0xFE 0x00...)
            let mut frame = [0u8; 80];
            frame[0] = 0xB8;
            frame[1] = 0xFF;
            frame[2] = 0xFE;
            let mut pcm = [0i16; 960];
            let n = dec.decode_frame(&frame, &mut pcm).expect("decode silence");
            assert_eq!(n, 320); // 20ms @ 16kHz
        }
    }
}
